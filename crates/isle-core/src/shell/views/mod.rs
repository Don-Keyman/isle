//! The island's own expanded views. Module views are drawn by their modules; these are
//! the ones that belong to nobody: Home, and the pages of Settings.
//!
//! The island knows this much about them and no more: the [`View`] names, and that
//! [`Views`] can `measure` and `draw` each. (The simulator knows one thing more, where
//! Home has its tiles: `tiles_drawn`. And the platform one: the name of the switch that
//! its tray menu has too, [`EXCLUDE_FROM_CAPTURE`].) Everything else in this directory
//! can change freely. A view works through the [`Host`] it is handed: read `host.config`,
//! list `host.modules()`, change settings with `host.edit(..)`, move on with `host.go(..)`.
//!
//! Where the user is in Settings is kept in [`Views`]: the page, and what is open or
//! waiting on it. None of it is a [`View`] of its own, because a change of view cross-fades
//! the whole panel, and here the header stays while what is under it changes. The island
//! forgets all of it ([`Views::default`]) when the view closes, when another takes its
//! place and when Settings is asked for from outside: Settings always opens on General.

mod home;
mod scenarios;
mod settings;
mod shortcuts;
mod standins;
#[cfg(test)]
mod tests;

pub use settings::EXCLUDE_FROM_CAPTURE;

use super::host::Host;
use crate::geom::{Size, Vec2};
use crate::gfx::Gfx;
use crate::sim::Scenario;
use crate::ui::Ui;
use std::collections::BTreeSet;

/// Scripted runs of the views for `isle-sim`, each `(name, script)`; they are listed as
/// `shell-<name>`.
pub fn scenarios() -> Vec<(&'static str, Scenario)> {
    scenarios::all()
}

/// For the simulator (`Sim::tile_center`): where Home has put its tiles on this thread
/// since this was last asked, each as its module's id and the middle of the tile, in
/// physical pixels on the monitor, which is what the pointer speaks. A tile whose middle
/// is scrolled out of sight is left out. Asking is what starts the noting, so the app,
/// which never asks, notes nothing.
pub(crate) fn tiles_drawn() -> Vec<(&'static str, Vec2)> {
    home::DRAWN.replace(Some(Vec::new())).unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Home,
    /// Settings, whichever page it is on.
    Settings,
}

impl View {
    /// The name in `shell.state`.
    pub fn name(self) -> &'static str {
        match self {
            View::Home => "home",
            View::Settings => "settings",
        }
    }
}

/// What the views keep between frames. (Widget state, such as scroll positions, lives in
/// the `Ui` and is forgotten when what it belongs to is not drawn.)
#[derive(Default)]
pub struct Views {
    /// The page of Settings that shows.
    page: settings::Page,
    /// The row of the Shortcuts page that is waiting for keys.
    capture: Option<shortcuts::Capture>,
    /// The modules whose options are open under their rows on the Modules page, by their
    /// places in the registry. Not views of their own: a new view starts with nothing its
    /// widgets remembered, so the list would jump back to its top, and the whole panel
    /// would cross-fade for rows that open under one of its rows.
    options: BTreeSet<usize>,
}

impl Views {
    /// The size the view wants, in logical pixels. The island caps it at 560 x 640 and at
    /// what fits on the screen.
    pub fn measure(&self, view: View, host: &Host, _gfx: &mut Gfx) -> Size {
        match view {
            View::Home => home::measure(host),
            View::Settings => settings::SIZE,
        }
    }

    /// Draws the view in `ui.rect()`, which is the whole panel.
    pub fn draw(&mut self, view: View, ui: &mut Ui, host: &mut Host) {
        match view {
            View::Home => home::draw(ui, host),
            View::Settings => settings::draw(self, ui, host),
        }
        // While a row waits the island registers no hotkey, so that a combination that is
        // bound already is read as keys instead of running its action, and it hands Escape
        // to the row. Said on every frame, also that nothing waits: that is what brings the
        // hotkeys back. Should the view close under a waiting row, the island ends it itself.
        host.capture_keys(self.capture.is_some());
    }
}
