//! System: CPU, GPU, RAM and network load.

use super::{Activity, Cx, Module, ModuleMeta, OptionKind, OptionSpec, Presentation, TileSpan};
use crate::color::Color;
use crate::geom::{rect, size, Rect, Size};
use crate::gfx::{Align, Gfx, Icon, PathBuilder};
use crate::sim::Sim;
use crate::sys::*;
use crate::ui::{Ui, THEME};

static META: ModuleMeta = ModuleMeta {
    id: "stats",
    name: "System",
    about: "Processor, graphics, memory and network load.",
    icon: Icon::Cpu,
    default_enabled: true,
    hidden: false,
    options: &[OptionSpec { key: "readout", label: "Show load in the pill", kind: OptionKind::Toggle { default: false } }],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Stats::default())
}

/// Seconds of history the sparklines show.
const SPAN: f64 = 60.0;
/// Samples come every second. After a pause this long nobody was watching, and what came before is history.
const STALE: f64 = 5.0;
/// The network's scale never goes below this many bytes a second, so that idle chatter looks idle.
const NET_FLOOR: f64 = 1e6;

#[derive(Default)]
struct Stats {
    /// Samples of the last `SPAN` seconds and when they came, oldest first.
    history: Vec<(f64, SystemStats)>,
    /// When a sample last had GPU stats.
    gpu_seen: Option<f64>,
}

impl Stats {
    fn record(&mut self, now: f64, sample: SystemStats) {
        if self.history.last().is_some_and(|(at, _)| now - at > STALE) {
            self.history.clear();
        }
        if sample.gpu.is_some() {
            self.gpu_seen = Some(now);
        }
        self.history.retain(|(at, _)| now - at < SPAN);
        self.history.push((now, sample));
    }

    /// The latest sample, unless it is old.
    fn current(&self, now: f64) -> Option<&SystemStats> {
        self.history.last().filter(|(at, _)| now - at <= STALE).map(|(_, sample)| sample)
    }

    /// Asks to be drawn again when what is on screen now is too old to be shown.
    fn expire(&self, ui: &mut Ui) {
        if let Some((at, _)) = self.history.last().filter(|(at, _)| ui.now() - at <= STALE) {
            ui.wake_in(at + STALE + 0.05 - ui.now());
        }
    }

    /// What the pill says, as (label, value). The GPU keeps its place for a minute without
    /// stats, so that the pill does not jump when they come and go.
    fn readout(&self, now: f64) -> Vec<(&'static str, String)> {
        let current = self.current(now);
        let mut parts = vec![("CPU", current.map_or("–".into(), |s| percent(s.cpu)))];
        if self.gpu_seen.is_some_and(|at| now - at < 60.0) {
            parts.push(("GPU", current.and_then(|s| s.gpu.as_ref()).map_or("–".into(), |gpu| percent(gpu.load))));
        }
        parts
    }

    /// One quantity over the last minute as a line, 0..=1. Skips samples that lack it.
    fn sparkline(&self, ui: &mut Ui, area: Rect, color: Color, value: impl Fn(&SystemStats) -> Option<f32>) {
        let Some(newest) = self.history.last().map(|(at, _)| *at) else { return };
        let points: Vec<(f32, f32)> = self.history.iter().filter_map(|(at, sample)| {
            let x = area.right() - ((newest - at) / SPAN) as f32 * area.w;
            Some((x, area.bottom() - 1.0 - fraction(value(sample)?) * (area.h - 2.0)))
        }).collect();
        let [first, .., last] = points[..] else { return };
        let (mut line, mut fill) = (PathBuilder::new(), PathBuilder::new());
        line.move_to(first.0, first.1);
        fill.move_to(first.0, area.bottom());
        for (i, (x, y)) in points.iter().enumerate() {
            if i > 0 {
                line.line_to(*x, *y);
            }
            fill.line_to(*x, *y);
        }
        fill.line_to(last.0, area.bottom());
        fill.close();
        if let (Some(line), Some(fill)) = (line.finish(), fill.finish()) {
            ui.canvas().fill_path(&fill, color.fade(0.1));
            ui.canvas().stroke_path(&line, 1.5, color);
        }
    }
}

fn fraction(value: f32) -> f32 {
    if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 }
}

fn percent(value: f32) -> String {
    format!("{:.0}%", fraction(value) * 100.0)
}

fn memory(sample: &SystemStats) -> f32 {
    fraction((sample.mem_used as f64 / sample.mem_total as f64) as f32) // (no total: not a number, so 0)
}

fn rate(bytes: f64) -> String {
    let bytes = if bytes.is_finite() { bytes.max(0.0) } else { 0.0 };
    match bytes {
        b if b < 999_500.0 => format!("{:.0} KB/s", b / 1e3),
        b if b < 9.95e6 => format!("{:.1} MB/s", b / 1e6),
        b => format!("{:.0} MB/s", b / 1e6),
    }
}

fn gigabytes(used: u64, total: u64) -> String {
    let gb = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
    if total == 0 { format!("{:.1} GB", gb(used)) } else { format!("{:.1} of {:.0} GB", gb(used), gb(total)) }
}

/// Space in the pill between a label and its value, and between two of those.
const LABEL_GAP: f32 = 5.0;
const PART_GAP: f32 = 22.0;

/// The widest value: each gets this much room, so that a changing load never resizes the pill.
const WIDEST: &str = "100%";

const VIEW: Size = size(440.0, 300.0);

impl Module for Stats {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn needs(&self, cx: &Cx) -> Vec<Capability> {
        // shortcut: with the readout on this also runs while something else covers the pill,
        // which a module cannot tell; narrow it if Cx ever says so.
        let seen = cx.visible && (cx.home_open || cx.view.is_some() || cx.flag("readout"));
        if seen { vec![Capability::Stats] } else { vec![] }
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        if let SysEvent::Stats(sample) = event {
            self.record(cx.now, sample.clone());
        }
    }

    fn activities(&self, cx: &Cx, out: &mut Vec<Activity>) {
        // (also before the first sample: with the hidden idle style this is what brings the island up)
        if cx.flag("readout") {
            out.push(Activity::live("load", 1, 0.0).expandable());
        }
    }

    fn measure(&self, _key: &str, presentation: Presentation, cx: &Cx, gfx: &mut Gfx) -> Size {
        match presentation {
            Presentation::Compact => {
                let parts = self.readout(cx.now);
                let mut width = 2.0 * THEME.pad_pill + PART_GAP * (parts.len() - 1) as f32;
                for (label, _) in &parts {
                    width += gfx.measure(label, &THEME.secondary(THEME.body)).w + LABEL_GAP;
                    width += gfx.measure(WIDEST, &THEME.primary(THEME.body)).w;
                }
                size(width, presentation.default_size().h)
            }
            Presentation::Expanded => VIEW,
            _ => presentation.default_size(),
        }
    }

    fn draw(&mut self, _key: &str, presentation: Presentation, ui: &mut Ui) {
        self.expire(ui);
        let area = ui.rect();
        match presentation {
            Presentation::Expanded => self.draw_view(ui),
            Presentation::Minimal => {
                let cpu = self.current(ui.now()).map_or(0.0, |sample| sample.cpu);
                ui.ring(area.inset(8.0), cpu, THEME.ink);
            }
            _ => {
                let parts = self.readout(ui.now());
                let value_w = ui.measure(WIDEST, &THEME.primary(THEME.body)).w;
                let labels: Vec<f32> = parts.iter().map(|(label, _)| ui.measure(label, &THEME.secondary(THEME.body)).w).collect();
                let total: f32 = labels.iter().map(|w| w + LABEL_GAP + value_w).sum::<f32>() + PART_GAP * (parts.len() - 1) as f32;
                let mut x = area.center().x - total / 2.0; // (a narrow readout is centered in the narrowest pill)
                for ((label, value), label_w) in parts.iter().zip(labels) {
                    ui.label(rect(x, area.y, label_w, area.h), label, &THEME.secondary(THEME.body));
                    x += label_w + LABEL_GAP;
                    ui.label_in(rect(x, area.y, value_w, area.h), value, Align::Right, &THEME.primary(THEME.body));
                    x += value_w + PART_GAP;
                }
            }
        }
    }

    fn tile(&self) -> Option<TileSpan> {
        Some(TileSpan::One)
    }

    fn draw_tile(&mut self, ui: &mut Ui) {
        let tile = ui.rect();
        if ui.tile("tile", tile).clicked {
            ui.open("");
        }
        self.expire(ui);
        let current = self.current(ui.now());
        let gpu = current.and_then(|sample| sample.gpu.as_ref());
        let cpu = current.map_or("–".into(), |sample| percent(sample.cpu));
        let load = gpu.map_or("–".into(), |gpu| percent(gpu.load));
        let (top, bottom) = tile.inset(12.0).split_top(28.0);
        for (row, label, value) in [(top, "CPU", cpu), (bottom, "GPU", load)] {
            ui.label(row, label, &THEME.secondary(THEME.body));
            ui.label_in(row, &value, Align::Right, &THEME.primary(THEME.title));
        }
        if let Some(temp) = gpu.and_then(temperature) {
            // clear of the widest value, so that it stays put
            let at = bottom.split_right(52.0).0;
            ui.label_in(at, &temp, Align::Right, &THEME.secondary(THEME.body));
        }
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        /// A minute of an ordinary PC: a load that comes and goes. `gpu`: 0 none, 1 no temperature, 2 all.
        fn sample(second: i32, gpu: u8) -> SysEvent {
            let t = second as f32;
            let wave = |period: f32, low: f32, high: f32| low + (high - low) * (0.5 + 0.5 * (t / period).sin() * (t * 0.9).cos());
            SysEvent::Stats(SystemStats {
                cpu: wave(7.0, 0.05, 0.6),
                mem_used: ((21.0 + t / 20.0) * (1u64 << 30) as f32) as u64,
                mem_total: 64 << 30,
                gpu: (gpu > 0).then(|| GpuStats {
                    name: "NVIDIA GeForce RTX 4070".into(),
                    load: if (20..45).contains(&(second % 60)) { wave(3.0, 0.8, 1.0) } else { 0.04 },
                    vram_used: 3 << 30,
                    vram_total: 12 << 30,
                    temp_c: (gpu > 1).then_some(54.0),
                }),
                net_down: wave(5.0, 0.0, 1.0) as f64 * 9e6,
                net_up: wave(11.0, 0.0, 1.0) as f64 * 2e6,
            })
        }
        fn minute(sim: &mut Sim, seconds: i32, gpu: u8) {
            for second in 0..seconds {
                sim.send(sample(second, gpu));
                sim.run(1.0);
            }
        }
        fn open(sim: &mut Sim) {
            sim.ipc("shell", "home", serde_json::Value::Null);
            sim.run(1.0);
            assert!(sim.click_tile("stats"));
            sim.run(1.0);
        }
        vec![
            ("view", |sim| {
                sim.columns = 2;
                open(sim);
                sim.snap("just opened: nothing known yet");
                minute(sim, 12, 2);
                sim.snap("after 12 seconds");
                minute(sim, 60, 2);
                sim.snap("a full minute");
                sim.run(6.0);
                minute(sim, 40, 1);
                sim.snap("after a pause; GPU without a temperature");
                sim.run(6.0);
                minute(sim, 40, 0);
                sim.snap("no GPU stats");
            }),
            ("tile", |sim| {
                sim.columns = 2;
                sim.ipc("shell", "home", serde_json::Value::Null);
                sim.run(1.0);
                sim.snap("nothing known yet");
                for (gpu, label) in [(2, "all there"), (1, "no temperature"), (0, "no GPU stats")] {
                    sim.send(sample(25, gpu));
                    sim.run(0.5);
                    sim.snap(label);
                }
            }),
            ("readout", |sim| {
                sim.ipc("shell", "config.set", serde_json::json!({ "path": "modules.stats.readout", "value": true }));
                sim.run(0.8);
                sim.snap("switched on");
                for (cpu, load, label) in [(0.07, 0.41, "a one-digit load"), (0.23, 0.41, "two digits"), (1.0, 1.0, "flat out: the same width")] {
                    let gpu = Some(GpuStats { load, ..Default::default() });
                    sim.send(SysEvent::Stats(SystemStats { cpu, gpu, ..Default::default() }));
                    sim.run(0.8);
                    sim.snap(label);
                }
                sim.send(SysEvent::Stats(SystemStats { cpu: 0.3, ..Default::default() }));
                sim.run(0.8);
                sim.snap("no GPU stats: the width stays for a minute");
                for _ in 0..62 {
                    sim.send(SysEvent::Stats(SystemStats { cpu: 0.3, ..Default::default() }));
                    sim.run(1.0);
                }
                sim.snap("a minute later");
                sim.enable("demo");
                sim.ipc("demo", "start", serde_json::json!({ "key": "a", "title": "Copying" }));
                sim.run(1.0);
                sim.snap("in the bubble");
            }),
        ]
    }
}

fn temperature(gpu: &GpuStats) -> Option<String> {
    gpu.temp_c.filter(|temp| temp.is_finite()).map(|temp| format!("{temp:.0} °C"))
}

impl Stats {
    /// Four quantities, two by two: name and value, the last minute, one line of detail.
    fn draw_view(&self, ui: &mut Ui) {
        const GAP: f32 = 24.0;
        let (title, grid) = ui.rect().inset(THEME.pad_panel).split_top(24.0);
        ui.label(title, "System", &THEME.primary(THEME.large));
        let grid = grid.split_top(12.0).1;
        let cell = |column: f32, row: f32| {
            let (w, h) = ((grid.w - GAP) / 2.0, (grid.h - 16.0) / 2.0);
            rect(grid.x + column * (w + GAP), grid.y + row * (h + 16.0), w, h)
        };
        let now = self.current(ui.now());
        let gpu = now.and_then(|sample| sample.gpu.as_ref());
        let dash = || "–".to_string();

        let peak = self.history.iter().map(|(_, sample)| fraction(sample.cpu)).fold(0.0, f32::max);
        let detail = now.map_or(String::new(), |_| format!("Peak {}", percent(peak)));
        let plot = block(ui, cell(0.0, 0.0), "Processor", &now.map_or_else(dash, |s| percent(s.cpu)), &detail);
        self.sparkline(ui, plot, THEME.ink, |s| Some(s.cpu));

        let detail = match (now, gpu) {
            (Some(_), None) => "Not available".into(),
            (_, Some(gpu)) => {
                let video = (gpu.vram_total > 0).then(|| gigabytes(gpu.vram_used, gpu.vram_total));
                temperature(gpu).into_iter().chain(video).collect::<Vec<_>>().join(", ")
            }
            _ => String::new(),
        };
        let plot = block(ui, cell(1.0, 0.0), "Graphics", &gpu.map_or_else(dash, |gpu| percent(gpu.load)), &detail);
        self.sparkline(ui, plot, THEME.ink, |s| s.gpu.as_ref().map(|gpu| gpu.load));

        let detail = now.map_or(String::new(), |s| gigabytes(s.mem_used, s.mem_total));
        let plot = block(ui, cell(0.0, 1.0), "Memory", &now.map_or_else(dash, |s| percent(memory(s))), &detail);
        self.sparkline(ui, plot, THEME.ink, |s| Some(memory(s)));

        let detail = now.map_or(String::new(), |s| format!("{} up", rate(s.net_up)));
        let plot = block(ui, cell(1.0, 1.0), "Network", &now.map_or_else(dash, |s| format!("{} down", rate(s.net_down))), &detail);
        // both directions on one scale (`max` passes over what is not a number)
        let top = self.history.iter().fold(NET_FLOOR, |top, (_, s)| top.max(s.net_down).max(s.net_up));
        self.sparkline(ui, plot, THEME.mute, |s| Some((s.net_up / top) as f32));
        self.sparkline(ui, plot, THEME.ink, |s| Some((s.net_down / top) as f32));
    }
}

/// The texts of one quantity in `cell`; returns the box for its sparkline, on its baseline.
fn block(ui: &mut Ui, cell: Rect, name: &str, value: &str, detail: &str) -> Rect {
    let (head, rest) = cell.split_top(20.0);
    ui.label(head, name, &THEME.secondary(THEME.body));
    ui.label_in(head, value, Align::Right, &THEME.primary(THEME.body));
    let (plot, foot) = rest.split_bottom(20.0);
    ui.label(foot, detail, &THEME.secondary(THEME.small));
    let plot = plot.inset_xy(0.0, 4.0);
    let (plot, baseline) = plot.split_bottom(1.0);
    ui.canvas().fill_rect(baseline, THEME.track);
    plot
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn sample(cpu: f32) -> SystemStats {
        SystemStats { cpu, mem_used: 18 << 30, mem_total: 64 << 30, ..Default::default() }
    }

    fn needs_stats(sim: &mut Sim) -> bool {
        sim.app().needs().contains(&Capability::Stats)
    }

    #[test]
    fn the_history_is_the_last_sixty_seconds() {
        let mut stats = Stats::default();
        for second in 0..200 {
            stats.record(second as f64, sample(second as f32 / 200.0));
        }
        assert_eq!(stats.history.len(), 60);
        assert_eq!(stats.history[0].0, 140.0);
        assert_eq!(stats.history[59].1.cpu, 199.0 / 200.0);
        // nobody watched for a while: a line across the gap would be made up
        stats.record(230.0, sample(0.5));
        assert_eq!(stats.history.len(), 1);
    }

    #[test]
    fn it_never_shows_by_itself_and_runs_the_provider_only_while_seen() {
        let mut sim = Sim::new().with_modules(&[new]);
        for _ in 0..3 {
            sim.send(SysEvent::Stats(sample(0.9)));
            sim.run(1.0);
        }
        assert_eq!(sim.state()["activities"], json!([]));
        assert!(!needs_stats(&mut sim));
        sim.ipc("shell", "home", Value::Null);
        sim.run(1.0);
        assert!(needs_stats(&mut sim), "the tile is on screen");
        sim.ipc("shell", "close", Value::Null);
        sim.run(1.0);
        assert!(!needs_stats(&mut sim));
    }

    #[test]
    fn a_click_on_the_tile_opens_the_view_and_the_view_needs_stats() {
        let mut sim = Sim::new().with_modules(&[new]);
        sim.ipc("shell", "home", Value::Null);
        sim.run(1.0);
        assert!(sim.click_tile("stats"));
        sim.run(1.0);
        assert_eq!(sim.state()["view"], "stats");
        assert!(needs_stats(&mut sim));
        sim.send(SysEvent::Stats(sample(0.9)));
        sim.run(1.0);
        assert!(!sim.update().animating, "between samples it sleeps");
    }

    #[test]
    fn a_load_leaves_the_screen_when_the_provider_goes_silent() {
        let mut sim = Sim::new().with_modules(&[new]);
        sim.ipc("shell", "config.set", json!({ "path": "modules.stats.readout", "value": true }));
        sim.run(3.0); // (the pill has settled)
        let dash = sim.frame().unwrap().rgba.clone();
        sim.send(SysEvent::Stats(sample(0.9)));
        sim.run(1.0);
        let load = sim.frame().unwrap().rgba.clone();
        assert!(load != dash);
        let wake = sim.update().next_wake.expect("a wake for when the sample is too old");
        assert!((3.5..4.5).contains(&wake), "{wake}");
        sim.run(4.5);
        assert!(sim.frame().unwrap().rgba != load, "a dash again");
        assert!(sim.update().next_wake.is_none(), "and nothing left to wait for");
    }

    #[test]
    fn the_readout_is_a_choice() {
        for idle in ["clock", "hidden"] {
            let mut sim = Sim::new().with_modules(&[new]);
            sim.ipc("shell", "config.set", json!({ "path": "appearance.idle", "value": idle }));
            sim.ipc("shell", "config.set", json!({ "path": "modules.stats.readout", "value": true }));
            sim.run(1.0);
            assert!(needs_stats(&mut sim), "also when only the readout keeps the island on screen");
            let state = sim.state();
            assert_eq!((&state["owner"]["module"], &state["activities"][0]["priority"]), (&json!("stats"), &json!(1)));
        }
    }

    #[test]
    fn the_readout_keeps_its_width() {
        let mut sim = Sim::new().with_modules(&[new]);
        sim.ipc("shell", "config.set", json!({ "path": "modules.stats.readout", "value": true }));
        // a second of load, and how wide the pill then is
        let width = |sim: &mut Sim, cpu: f32, gpu: Option<f32>| {
            let gpu = gpu.map(|load| GpuStats { load, ..Default::default() });
            sim.send(SysEvent::Stats(SystemStats { gpu, ..sample(cpu) }));
            sim.run(1.0);
            sim.state()["glass"]["w"].as_f64().unwrap()
        };
        let full = width(&mut sim, 1.0, Some(1.0));
        for (cpu, gpu) in [(0.99, 1.0), (0.1, 0.99), (0.09, 0.0)] {
            assert_eq!(width(&mut sim, cpu, Some(gpu)), full, "{cpu} {gpu}");
        }
        for second in 0..58 {
            assert_eq!(width(&mut sim, 0.5, None), full, "{second} s without GPU stats");
        }
        for _ in 0..4 {
            width(&mut sim, 0.5, None);
        }
        assert!(width(&mut sim, 0.5, None) < full - 20.0, "after a minute the GPU is gone");
        assert_eq!(width(&mut sim, 0.5, Some(0.5)), full);
    }

    #[test]
    fn numbers_read_well_and_odd_ones_do_no_harm() {
        assert_eq!([percent(0.234), percent(1.7), percent(f32::NAN)], ["23%", "100%", "0%"]);
        assert_eq!([rate(0.0), rate(80_400.0), rate(1_234_000.0), rate(118e6), rate(f64::NAN)], ["0 KB/s", "80 KB/s", "1.2 MB/s", "118 MB/s", "0 KB/s"]);
        assert_eq!(gigabytes(18 << 30, 64 << 30), "18.0 of 64 GB");
        assert_eq!(gigabytes(3 << 29, 0), "1.5 GB");
        assert_eq!(memory(&SystemStats::default()), 0.0, "no total yet");
    }
}
