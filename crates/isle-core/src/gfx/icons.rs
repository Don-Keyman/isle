//! Lucide icons (ISC license, see `assets/icons/LICENSE`), embedded as SVG and
//! rasterized on demand to alpha masks that are tinted when drawn.

use resvg::usvg;
use std::collections::HashMap;
use std::sync::Arc;

macro_rules! icons {
    ($($variant:ident => $name:literal,)*) => {
        /// One of the embedded Lucide icons. Variants are the Lucide names in CamelCase.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon {
            $($variant,)*
        }

        impl Icon {
            /// Every icon, in declaration order.
            pub const ALL: &'static [Icon] = &[$(Icon::$variant,)*];

            /// The kebab-case Lucide name, e.g. `"skip-forward"`.
            pub fn name(self) -> &'static str {
                match self {
                    $(Icon::$variant => $name,)*
                }
            }

            fn svg(self) -> &'static str {
                match self {
                    $(Icon::$variant => include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"), "/../../assets/icons/", $name, ".svg"
                    )),)*
                }
            }
        }
    };
}

icons! {
    Play => "play",
    Pause => "pause",
    SkipBack => "skip-back",
    SkipForward => "skip-forward",
    Volume => "volume",
    VolumeX => "volume-x",
    Volume1 => "volume-1",
    Volume2 => "volume-2",
    Mic => "mic",
    MicOff => "mic-off",
    Sun => "sun",
    Moon => "moon",
    Timer => "timer",
    AlarmClock => "alarm-clock",
    Clock => "clock",
    Bell => "bell",
    BellOff => "bell-off",
    Clipboard => "clipboard",
    Copy => "copy",
    Download => "download",
    Upload => "upload",
    Folder => "folder",
    File => "file",
    Cpu => "cpu",
    MemoryStick => "memory-stick",
    HardDrive => "hard-drive",
    Activity => "activity",
    Gauge => "gauge",
    Thermometer => "thermometer",
    Monitor => "monitor",
    Camera => "camera",
    Video => "video",
    MapPin => "map-pin",
    Settings => "settings",
    X => "x",
    Check => "check",
    Plus => "plus",
    Minus => "minus",
    ChevronUp => "chevron-up",
    ChevronDown => "chevron-down",
    ChevronLeft => "chevron-left",
    ChevronRight => "chevron-right",
    RotateCcw => "rotate-ccw",
    Lock => "lock",
    Power => "power",
    Coffee => "coffee",
    Keyboard => "keyboard",
    Mouse => "mouse",
    Headphones => "headphones",
    Gamepad2 => "gamepad-2",
    Usb => "usb",
    Plug => "plug",
    Zap => "zap",
    Music => "music",
    Speaker => "speaker",
    Bluetooth => "bluetooth",
    Wifi => "wifi",
    WifiOff => "wifi-off",
    EthernetPort => "ethernet-port",
    Battery => "battery",
    BatteryLow => "battery-low",
    BatteryMedium => "battery-medium",
    BatteryFull => "battery-full",
    BatteryCharging => "battery-charging",
    Eye => "eye",
    EyeOff => "eye-off",
    Pin => "pin",
    PinOff => "pin-off",
    GripHorizontal => "grip-horizontal",
    Ellipsis => "ellipsis",
    SlidersHorizontal => "sliders-horizontal",
    Calendar => "calendar",
    Terminal => "terminal",
    Hammer => "hammer",
    Package => "package",
    CircleAlert => "circle-alert",
    TriangleAlert => "triangle-alert",
    Info => "info",
    Shield => "shield",
    Trash2 => "trash-2",
    Image => "image",
    Files => "files",
    Link => "link",
    Search => "search",
    Sparkles => "sparkles",
    CirclePlay => "circle-play",
    Square => "square",
    Circle => "circle",
    Loader => "loader",
    ArrowDownToLine => "arrow-down-to-line",
    Hourglass => "hourglass",
    TimerReset => "timer-reset",
    ArrowBigUpDash => "arrow-big-up-dash",
    Hash => "hash",
}

impl Icon {
    /// Looks an icon up by its kebab-case Lucide name (this is what arrives over IPC).
    /// Also accepts the older Lucide names of renamed icons and a few nicknames.
    pub fn from_name(name: &str) -> Option<Icon> {
        let name = match name {
            "play-circle" => "circle-play",
            "alert-circle" => "circle-alert",
            "alert-triangle" => "triangle-alert",
            "more-horizontal" => "ellipsis",
            "caps-lock" => "arrow-big-up-dash",
            "stopwatch" => "timer-reset",
            other => other,
        };
        Icon::ALL.iter().copied().find(|icon| icon.name() == name)
    }
}

/// Alpha masks by (icon, pixel size).
#[derive(Default)]
pub(crate) struct IconCache {
    masks: HashMap<(Icon, u32), Arc<[u8]>>,
}

impl IconCache {
    /// The icon as a `px` x `px` coverage mask (one byte per pixel).
    pub(crate) fn mask(&mut self, icon: Icon, px: u32) -> Arc<[u8]> {
        // shortcut: the cache is emptied when full instead of evicting the oldest;
        // upgrade if icons are ever drawn at hundreds of distinct sizes.
        if self.masks.len() >= 1024 {
            self.masks.clear();
        }
        self.masks.entry((icon, px)).or_insert_with(|| rasterize(icon, px)).clone()
    }
}

fn rasterize(icon: Icon, px: u32) -> Arc<[u8]> {
    let tree = usvg::Tree::from_str(icon.svg(), &usvg::Options::default(), &usvg::Resolvers::default());
    let (Ok(tree), Some(mut pixmap)) = (tree, tiny_skia::Pixmap::new(px, px)) else {
        return Arc::from(Vec::new());
    };
    let size = tree.size();
    let transform = tiny_skia::Transform::from_scale(px as f32 / size.width(), px as f32 / size.height());
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    pixmap.pixels().iter().map(|p| p.alpha()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_found_by_its_name() {
        assert!(Icon::ALL.len() >= 90, "{} icons", Icon::ALL.len());
        for &icon in Icon::ALL {
            assert_eq!(Icon::from_name(icon.name()), Some(icon), "{}", icon.name());
            assert!(icon.name().chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
        }
    }

    #[test]
    fn old_names_and_nicknames_resolve_and_unknown_ones_do_not() {
        assert_eq!(Icon::from_name("skip-forward"), Some(Icon::SkipForward));
        assert_eq!(Icon::from_name("play-circle"), Some(Icon::CirclePlay));
        assert_eq!(Icon::from_name("alert-circle"), Some(Icon::CircleAlert));
        assert_eq!(Icon::from_name("alert-triangle"), Some(Icon::TriangleAlert));
        assert_eq!(Icon::from_name("more-horizontal"), Some(Icon::Ellipsis));
        assert_eq!(Icon::from_name("caps-lock"), Some(Icon::ArrowBigUpDash));
        assert_eq!(Icon::from_name("stopwatch"), Some(Icon::TimerReset));
        for bad in ["", "Play", "play ", "no-such-icon", "../play"] {
            assert_eq!(Icon::from_name(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn every_icon_rasterizes_to_a_mostly_empty_mask_with_some_ink() {
        let mut cache = IconCache::default();
        for &icon in Icon::ALL {
            for px in [12u32, 16, 20, 33] {
                let mask = cache.mask(icon, px);
                assert_eq!(mask.len(), (px * px) as usize, "{} at {px}", icon.name());
                // line icons: some ink, but mostly empty (in units of fully covered pixels)
                let ink = mask.iter().map(|&a| a as f32 / 255.0).sum::<f32>();
                assert!(ink >= px as f32 / 3.0 && ink < (px * px) as f32 / 2.0, "{} at {px} px has {ink} px of ink", icon.name());
            }
        }
        assert!(Arc::ptr_eq(&cache.mask(Icon::Play, 16), &cache.mask(Icon::Play, 16)), "masks are cached");
        assert!(cache.mask(Icon::Play, 0).is_empty());
    }
}
