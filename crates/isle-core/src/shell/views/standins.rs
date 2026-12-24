//! Modules that only stand in for real ones, for the scenarios and tests of Home and
//! Settings: each has a made-up tile, and between them they have options of every kind
//! and a few actions for shortcuts. They are in no registry; a scenario or a test puts
//! the ones it wants on the island: `Sim::new().with_modules(&[standin::<0>, standin::<4>])`.

use crate::geom::Rect;
use crate::gfx::Icon;
use crate::modules::{Module, ModuleMeta, OptionKind, OptionSpec, Presentation, TileSpan};
use crate::ui::{Ui, THEME};

struct StandIn {
    meta: ModuleMeta,
    span: TileSpan,
    /// The line under the name on its tile.
    value: &'static str,
    hotkeys: &'static [(&'static str, &'static str)],
}

type Actions = &'static [(&'static str, &'static str)];

#[allow(clippy::too_many_arguments)]
const fn made_up(
    id: &'static str,
    name: &'static str,
    about: &'static str,
    icon: Icon,
    span: TileSpan,
    value: &'static str,
    options: &'static [OptionSpec],
    hotkeys: Actions,
) -> StandIn {
    StandIn { meta: ModuleMeta { id, name, about, icon, default_enabled: true, hidden: false, options }, span, value, hotkeys }
}

const fn toggle(key: &'static str, label: &'static str, default: bool) -> OptionSpec {
    OptionSpec { key, label, kind: OptionKind::Toggle { default } }
}

const fn slider(key: &'static str, label: &'static str, min: f32, max: f32, step: f32, default: f32) -> OptionSpec {
    OptionSpec { key, label, kind: OptionKind::Slider { min, max, step, default } }
}

const fn choice(key: &'static str, label: &'static str, choices: Actions, default: &'static str) -> OptionSpec {
    OptionSpec { key, label, kind: OptionKind::Choice { choices, default } }
}

use TileSpan::{One, Two};

/// 0 to 11 are named after the modules of the design, with tiles of one and of both columns
/// mixed. 12 has texts that nobody chose to be nice to a layout.
static STANDINS: [StandIn; 13] = [
    made_up(
        "media",
        "Media",
        "What is playing, with its cover and controls.",
        Icon::Music,
        Two,
        "Weightless by Marconi Union",
        &[
            toggle("spectrum", "Show the spectrum", true),
            slider("bars", "Spectrum bars", 4.0, 16.0, 1.0, 8.0),
            choice("color", "Color", &[("cover", "From the cover"), ("violet", "Violet")], "cover"),
        ],
        &[("play", "Play or pause"), ("next", "Next track"), ("previous", "Previous track")],
    ),
    made_up(
        "sound",
        "Sound",
        "Volume changes, the app mixer and the output device.",
        Icon::Volume2,
        One,
        "Speakers at 42%",
        &[slider("step", "Wheel step", 0.5, 5.0, 0.5, 2.0)],
        &[("mute", "Mute or unmute")],
    ),
    made_up(
        "timers",
        "Timers",
        "Timers and a stopwatch.",
        Icon::Timer,
        One,
        "Tea, 3:20 left",
        &[choice(
            "ending",
            "When a timer ends",
            &[
                ("chime", "Chime once"),
                ("repeat", "Chime until it is dismissed"),
                ("edge", "Flash the edge without a sound"),
                ("banner", "Show a banner"),
                ("nothing", "Do nothing"),
            ],
            "chime",
        )],
        &[("start", "Start a five-minute timer"), ("stopwatch", "Start or stop the stopwatch")],
    ),
    made_up("activities", "Live activities", "What scripts post with the isle command.", Icon::Terminal, Two, "cargo build, 1:12 so far", &[], &[]),
    made_up("stats", "System", "Processor, graphics, memory and network.", Icon::Cpu, One, "CPU 12%, 54 °C", &[], &[]),
    made_up("clipboard", "Clipboard", "A pulse on copy, and what was copied lately.", Icon::Clipboard, One, "Copied 3 minutes ago", &[], &[]),
    made_up(
        "quick",
        "Quick actions",
        "Keep awake, dark mode, lock, display off, screenshot.",
        Icon::Zap,
        Two,
        "Keep awake is off",
        &[],
        &[("awake", "Keep awake on or off")],
    ),
    made_up("shelf", "Shelf", "Files parked by drag and drop.", Icon::Folder, One, "2 files", &[], &[]),
    made_up("devices", "Devices", "Devices that come and go, and ejecting drives.", Icon::Usb, One, "Nothing to eject", &[], &[]),
    made_up("network", "Network", "Connectivity changes.", Icon::EthernetPort, One, "Ethernet, VPN up", &[], &[]),
    made_up("downloads", "Downloads", "Browser downloads in flight and finished.", Icon::Download, One, "Nothing in flight", &[], &[]),
    made_up("privacy", "Privacy", "Which app is using the microphone, the camera or the location.", Icon::Shield, One, "Nothing is listening", &[], &[]),
    made_up(
        "odd",
        "A module with a name that goes on for longer than any row or tile has room for, 東京事変 群青日和 مرحبا بالعالم",
        "Its description is no shorter: Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. שלום עולם 你好世界 안녕하세요 🎧",
        Icon::Sparkles,
        One,
        "Pneumonoultramicroscopicsilicovolcanoconiosis",
        &[
            toggle("long", "An option whose label is far longer than the row it is in can show on its one line", false),
            choice("wide", "A choice of long names", &[("a", "東京事変 群青日和 (ライブ)"), ("b", "مرحبا بالعالم שלום עולם"), ("c", "Pneumonoultramicroscopicsilicovolcanoconiosis")], "a"),
            slider("flat", "A slider with nowhere to go", 3.0, 3.0, 0.0, 3.0),
        ],
        &[("long", "An action whose label is far longer than the row it is listed in can show on its one line")],
    ),
];

struct Shown(&'static StandIn);

/// Stand-in number `N`, as the registry lists a module: `standin::<3>`.
pub(super) fn standin<const N: usize>() -> Box<dyn Module> {
    Box::new(Shown(&STANDINS[N]))
}

impl Module for Shown {
    fn meta(&self) -> &'static ModuleMeta {
        &self.0.meta
    }

    fn tile(&self) -> Option<TileSpan> {
        Some(self.0.span)
    }

    /// A tile as the guide describes one: icon and name, and under them the one value that matters.
    fn draw_tile(&mut self, ui: &mut Ui) {
        let rect = ui.rect();
        if ui.tile("tile", rect).clicked {
            ui.open("");
        }
        let (top, bottom) = rect.inset(12.0).split_top(24.0);
        let (icon, name) = top.split_left(18.0);
        ui.icon(icon, self.0.meta.icon, THEME.ink);
        ui.label(Rect { x: name.x + 8.0, w: name.w - 8.0, ..name }, self.0.meta.name, &THEME.primary(THEME.body));
        ui.label(bottom, self.0.value, &THEME.secondary(THEME.small));
    }

    fn draw(&mut self, _key: &str, presentation: Presentation, ui: &mut Ui) {
        if presentation == Presentation::Expanded {
            let top = ui.rect().inset(THEME.pad_panel).split_top(28.0).0;
            ui.label(top, self.0.meta.name, &THEME.primary(THEME.large));
        }
    }

    fn hotkeys(&self) -> Actions {
        self.0.hotkeys
    }
}
