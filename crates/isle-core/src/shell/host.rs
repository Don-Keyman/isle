//! What the island's own views (Home, Settings) are given to work with: the settings,
//! the modules, and a way to ask the island for things. This is the seam between the
//! island and `views/`; a view never reaches into the island directly.

use super::views::View;
use crate::app::{Env, WallClock};
use crate::config::Config;
use crate::geom::Rect;
use crate::gfx::Icon;
use crate::modules::{Cx, Module, ModuleMeta, Outbox, TileSpan};
use crate::sys::{Capability, HotkeySpec};
use crate::ui::Ui;

/// One module and what the island keeps about it.
pub(crate) struct Slot {
    pub module: Box<dyn Module>,
    pub new: fn() -> Box<dyn Module>,
    pub meta: &'static ModuleMeta,
    pub enabled: bool,
    /// It panicked: off until the island starts again, whatever the settings say.
    pub broken: bool,
    /// When it asked for its next `tick`.
    pub wake: Option<f64>,
    /// What it asked the platform to run, as of the last update.
    pub needs: Vec<Capability>,
    /// It has had the PC kept awake (`Command::KeepAwake(true)`) and has not ended that.
    pub awake: bool,
}

/// One call into a module. Modules are fed with other apps' titles, covers and device
/// names, and a panic in one of them must not end the island, and with it the tray, the
/// pipe, the hotkeys and every other module. So the panic stops here: the answer is None
/// and the module's index goes on `broken`, for the island to switch the module off
/// (`Island::retire`). This works only while panics unwind: see the workspace `Cargo.toml`.
///
/// The island switches it off at the end of the step it is in, and within one step a
/// module can be called more than once (the pill and the bubble of one frame, a tile that
/// is drawn twice). So a module that is on `broken` already is not called again: the
/// answer is None at once, and nothing that the broken module would ask for is seen.
pub(crate) fn guarded<R>(broken: &mut Vec<usize>, index: usize, call: impl FnOnce() -> R) -> Option<R> {
    if broken.contains(&index) {
        return None;
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(call)) {
        Ok(result) => Some(result),
        Err(payload) => {
            // In this crate's tests a module's panic is the test's failure, as it always
            // was: an island that went on without the module would hide it.
            #[cfg(test)]
            if !CATCHING.get() {
                std::panic::resume_unwind(payload);
            }
            std::mem::forget(payload); // (dropping what was thrown can panic as well)
            broken.push(index);
            None
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Set by the test of the guard itself, which wants the panics caught as the app catches them.
    pub(crate) static CATCHING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The context for what the island draws itself, which belongs to no module.
pub(crate) static SHELL: ModuleMeta = ModuleMeta {
    id: "shell",
    name: "Isle",
    about: "The island itself.",
    icon: Icon::Circle,
    default_enabled: true,
    hidden: true,
    options: &[],
};

/// What every module is told with every call, as of the last update.
#[derive(Clone, Copy)]
pub(crate) struct Facts {
    pub now: f64,
    pub wall: WallClock,
    pub visible: bool,
    pub home_open: bool,
    pub any_view_open: bool,
}

impl Facts {
    /// The context for one call into a module (or into a view, with `SHELL`).
    pub fn cx<'a>(
        self,
        config: &'a Config,
        env: &'a Env,
        meta: &'static ModuleMeta,
        view: Option<&'a str>,
        out: &'a mut Outbox,
    ) -> Cx<'a> {
        Cx {
            now: self.now,
            wall: self.wall,
            config,
            data_dir: env.data_dir.as_deref(),
            session: env.session.as_deref(),
            visible: self.visible,
            home_open: self.home_open,
            any_view_open: self.any_view_open,
            view,
            meta,
            out,
        }
    }
}

/// A change to the settings, to be made after the frame.
type Edit = Box<dyn FnOnce(&mut Config)>;

/// What views asked for while they were drawn; the island acts on it after the frame.
#[derive(Default)]
pub(crate) struct Requests {
    pub edits: Vec<Edit>,
    pub go: Option<View>,
    pub close: bool,
    /// Whether the view is reading key combinations, if it said.
    pub capture: Option<bool>,
    /// What modules asked for while their tiles were drawn, by module index.
    pub outs: Vec<(usize, Outbox)>,
    /// The modules that panicked while their tiles were drawn.
    pub broken: Vec<usize>,
}

/// One row of [`Host::modules`].
#[derive(Clone, Copy)]
pub struct ModuleInfo {
    /// Its place in the registry: the handle for [`Host::draw_tile`].
    pub index: usize,
    pub meta: &'static ModuleMeta,
    pub enabled: bool,
    /// It panicked: it is off until Isle starts again, whatever the settings say.
    pub broken: bool,
    /// Its tile on Home, if it is on and has one.
    pub tile: Option<TileSpan>,
    /// The actions it offers for hotkeys: `(action id, label)`, bound in the config as `<module id>.<action id>`.
    pub hotkeys: &'static [(&'static str, &'static str)],
}

/// The island, as a view sees it.
pub struct Host<'a> {
    /// The settings as they are. Change them with [`edit`](Self::edit).
    pub config: &'a Config,
    /// Where the config file and the data folder are.
    pub env: &'a Env,
    /// Whether Isle starts with Windows, once the platform has said. Change it by sending
    /// `Command::SetAutostart`; the platform answers and this follows.
    pub autostart: Option<bool>,
    /// The settings could not be written to their file, and that is still so.
    pub save_failed: bool,
    pub(crate) refused: &'a [HotkeySpec],
    pub(crate) slots: &'a mut [Slot],
    pub(crate) facts: Facts,
    pub(crate) requests: &'a mut Requests,
}

impl Host<'_> {
    /// Every module in registry order. Leave those with `meta.hidden` out of lists of
    /// modules (their tiles, if they have any, still belong on Home).
    pub fn modules(&self) -> impl Iterator<Item = ModuleInfo> + '_ {
        self.slots.iter().enumerate().map(|(index, slot)| ModuleInfo {
            index,
            meta: slot.meta,
            enabled: slot.enabled,
            broken: slot.broken,
            tile: slot.module.tile().filter(|_| slot.enabled),
            hotkeys: slot.module.hotkeys(),
        })
    }

    /// Whether the platform could not register the shortcut that this action has now.
    pub fn refused(&self, action: &str) -> bool {
        self.refused.iter().any(|spec| spec.id == action && self.config.hotkeys.get(action) == Some(&spec.combo))
    }

    /// Changes the settings. The change applies after this frame: it takes effect live
    /// (modules start and stop, the island moves) and is saved to the config file.
    pub fn edit(&mut self, edit: impl FnOnce(&mut Config) + 'static) {
        self.requests.edits.push(Box::new(edit));
    }

    /// Switches a module on or off.
    pub fn set_enabled(&mut self, id: &'static str, on: bool) {
        self.edit(move |config| config.modules.entry(id.into()).or_default().enabled = Some(on));
    }

    /// Shows another of the island's own views in place of this one.
    pub fn go(&mut self, view: View) {
        self.requests.go = Some(view);
    }

    /// Closes the view.
    pub fn close(&mut self) {
        self.requests.close = true;
    }

    /// Says whether this view is waiting for the user to press a key combination, as a
    /// row that binds a shortcut does. While it is, the island registers no global hotkey,
    /// so that a combination that is already bound arrives as keys instead of running its
    /// action, and Escape arrives in `ui.input().keys` like any other key instead of
    /// closing the view. Call it on every frame with what is true in that frame; the last
    /// call stands. Whatever was said, the reading is over when another view takes this
    /// one's place (also in the same frame) and when the view closes: the hotkeys are back
    /// from then on. After a reading, the next press of Escape closes the view; what a
    /// held Escape repeats does not, so the key that ended the reading can stay down.
    pub fn capture_keys(&mut self, on: bool) {
        self.requests.capture = Some(on);
    }

    /// Draws the Home tile of module `index` (from [`modules`](Self::modules)) in `rect`.
    /// The module's own widgets work inside it, and it can open its expanded view.
    pub fn draw_tile(&mut self, index: usize, rect: Rect, ui: &mut Ui) {
        let Some(slot) = self.slots.get_mut(index).filter(|slot| slot.enabled) else { return };
        let mut out = Outbox::default();
        let cx = self.facts.cx(self.config, self.env, slot.meta, None, &mut out);
        if guarded(&mut self.requests.broken, index, || ui.nested(cx, rect, |ui| slot.module.draw_tile(ui))).is_some() {
            self.requests.outs.push((index, out));
        }
    }
}
