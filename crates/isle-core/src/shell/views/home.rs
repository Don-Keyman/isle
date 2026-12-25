//! Home: what opens when the island is right-clicked. The time and the date, the way into
//! Settings, and the tiles of the modules that are on.

use super::super::host::{Host, ModuleInfo};
use super::View;
use crate::app::LocalTime;
use crate::geom::{rect, size, vec2, Rect, Size, Vec2};
use crate::gfx::Icon;
use crate::modules::TileSpan;
use crate::ui::{Ui, THEME};
use serde_json::Value;
use std::cell::RefCell;

thread_local! {
    /// Where the tiles were drawn, for the simulator: see [`super::tiles_drawn`]. None until that asks.
    pub(super) static DRAWN: RefCell<Option<Vec<(&'static str, Vec2)>>> = const { RefCell::new(None) };
}

/// The line with the time and the gear, and the space under it.
const HEADER: f32 = 32.0;
const GAP: f32 = 16.0;
/// Taller than this, the tiles scroll under the header. It is six rows of tiles, the most
/// that fit whole under the island's own limit for a view (640). The modules that are on
/// by default fill five (536), so Home as a new user first sees it shows whole, and so it
/// does with one more row.
const MAX_HEIGHT: f32 = 628.0;
/// The line Home shows in place of tiles when no module has one. (With it Home is 120
/// tall, and no panel is lower than that.)
const EMPTY: f32 = 32.0;

const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// The tiles Home shows: those of the modules that are on and have one, in registry order.
fn tiles<'a>(host: &'a Host) -> impl Iterator<Item = (ModuleInfo, TileSpan)> + 'a {
    host.modules().filter_map(|module| Some((module, module.tile?)))
}

/// Where each tile goes, relative to the grid's corner, and the height of the grid: two
/// columns, filled in the order given. A two-column tile starts a row of its own. The cell
/// that a one-column tile then leaves empty beside it goes to the next one-column tile,
/// so no row keeps a hole while a tile that fits it follows.
fn pack<T>(spans: impl IntoIterator<Item = (T, TileSpan)>) -> (Vec<(T, Rect)>, f32) {
    let (one, step) = (TileSpan::One.size(), TileSpan::One.size().h + TileSpan::GAP);
    // (the row whose second column is still free: there is never more than one)
    let (mut placed, mut rows, mut hole) = (Vec::new(), 0, None);
    for (tile, span) in spans {
        let (column, row) = match (span, hole.take()) {
            (TileSpan::One, Some(row)) => (1, row),
            (_, open) => {
                hole = if span == TileSpan::One { Some(rows) } else { open };
                rows += 1;
                (0, rows - 1)
            }
        };
        placed.push((tile, rect(column as f32 * (one.w + TileSpan::GAP), row as f32 * step, span.size().w, span.size().h)));
    }
    (placed, (rows as f32 * step - TileSpan::GAP).max(0.0))
}

/// The time and the day for the header. The time is written as the clock module writes
/// it: its 12 or 24 hour option counts here too.
fn texts(now: LocalTime, hours_24: bool) -> (String, String) {
    let time = match hours_24 {
        true => format!("{:02}:{:02}", now.hour, now.minute),
        false => format!("{}:{:02}", (now.hour + 11) % 12 + 1, now.minute),
    };
    let month = MONTHS[(now.month as usize + 11) % 12];
    (time, format!("{}, {month} {}", WEEKDAYS[now.weekday as usize % 7], now.day))
}

pub fn measure(host: &Host) -> Size {
    let grid = pack(tiles(host)).1;
    let content = if grid > 0.0 { grid } else { EMPTY };
    size(TileSpan::Two.size().w + 2.0 * THEME.pad_panel, (2.0 * THEME.pad_panel + HEADER + GAP + content).min(MAX_HEIGHT))
}

pub fn draw(ui: &mut Ui, host: &mut Host) {
    let body = ui.rect().inset(THEME.pad_panel);
    let (header, rest) = body.split_top(HEADER);

    let format = host.config.modules.get("clock").and_then(|clock| clock.options.get("format"));
    let (time, date) = texts(ui.cx.wall.local(), format.and_then(Value::as_str) == Some("24h"));
    let time = ui.label(header, &time, &THEME.primary(THEME.large)).w;
    // (the smaller line sits on the baseline of the larger: capitals are 0.7 of a size)
    let lower = 0.35 * (THEME.large - THEME.body);
    let date_box = Rect { x: header.x + time + 10.0, y: header.y + lower, w: header.w - time - 10.0 - HEADER, ..header };
    ui.label(date_box, &date, &THEME.secondary(THEME.body));
    ui.wake_in(60.0 - ui.cx.wall.local_secs().rem_euclid(60.0));
    // (the gear itself, not the round button around it, ends where the tiles end)
    if ui.icon_button("settings", Rect { x: header.right() - 24.0, w: HEADER, ..header }, Icon::Settings) {
        host.go(View::Settings);
    }

    let (mut placed, grid) = pack(tiles(host));
    // Drawn as they are read, row by row: that is the way Tab then goes, also past a tile
    // that moved up into a hole.
    placed.sort_by(|(_, a), (_, b)| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    // (the scroll area runs 10 px into the panel's padding, where its thumb then sits)
    let area = Rect { y: rest.y + GAP, h: rest.h - GAP, w: body.w + 10.0, ..rest };
    if placed.is_empty() {
        let line = Rect { h: EMPTY, w: body.w, ..area };
        ui.label(line, "No tiles to show. Switch modules on in Settings.", &THEME.secondary(THEME.body));
        return;
    }
    ui.scroll("tiles", area, grid, |ui| {
        let corner = vec2(ui.rect().x, ui.rect().y);
        for (module, tile) in placed {
            let tile = tile.translate(corner);
            // (for the simulator: a tile can be clicked in its middle while that is inside the box)
            if area.contains(tile.center()) {
                let middle = tile.center() * ui.canvas().scale();
                DRAWN.with_borrow_mut(|drawn| {
                    if let Some(drawn) = drawn {
                        drawn.push((module.meta.id, middle));
                    }
                });
            }
            host.draw_tile(module.index, tile, ui);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Columns and rows of a packed grid, in the order the tiles were given.
    fn cells(spans: &[TileSpan]) -> (Vec<(u8, u8)>, f32) {
        let (placed, height) = pack(spans.iter().copied().enumerate());
        let order: Vec<usize> = placed.iter().map(|(index, _)| *index).collect();
        assert_eq!(order, (0..spans.len()).collect::<Vec<_>>(), "every tile, in the order given");
        for ((_, tile), span) in placed.iter().zip(spans) {
            assert_eq!(tile.size(), span.size());
        }
        (placed.iter().map(|(_, tile)| ((tile.x / 196.0) as u8, (tile.y / 92.0) as u8)).collect(), height)
    }

    #[test]
    fn the_grid_is_packed_densely_in_registry_order() {
        use TileSpan::{One, Two};
        assert_eq!(cells(&[]), (vec![], 0.0));
        assert_eq!(cells(&[One]), (vec![(0, 0)], 80.0));
        assert_eq!(cells(&[Two]), (vec![(0, 0)], 80.0));
        assert_eq!(cells(&[One, One, One]), (vec![(0, 0), (1, 0), (0, 1)], 172.0));
        // a one-column tile after a two-column one moves up into the hole the first left
        assert_eq!(cells(&[One, Two, One]), (vec![(0, 0), (0, 1), (1, 0)], 172.0));
        assert_eq!(cells(&[One, Two, Two, One, One]), (vec![(0, 0), (0, 1), (0, 2), (1, 0), (0, 3)], 4.0 * 92.0 - 12.0));
        // a hole stays only while nothing that fits it follows
        assert_eq!(cells(&[Two, One, Two]), (vec![(0, 0), (0, 1), (0, 2)], 264.0));
        assert_eq!(cells(&[One; 12]).1, 6.0 * 92.0 - 12.0);
        assert_eq!(2.0 * THEME.pad_panel + HEADER + GAP + cells(&[One; 12]).1, MAX_HEIGHT, "which is all that Home shows without scrolling");
        let mixed = [One, Two, One, One, Two, One, One, One, Two, One, One, One];
        assert_eq!(cells(&mixed).0, [(0, 0), (0, 1), (1, 0), (0, 2), (0, 3), (1, 2), (0, 4), (1, 4), (0, 5), (0, 6), (1, 6), (0, 7)]);
    }

    #[test]
    fn the_header_says_the_time_as_the_clock_does_and_the_day() {
        let at = |unix_secs: f64| crate::app::WallClock { unix_secs, utc_offset_secs: 0 }.local();
        assert_eq!(texts(crate::sim::START.local(), false), ("9:41".to_string(), "Thursday, December 24".to_string()));
        assert_eq!(texts(crate::sim::START.local(), true).0, "09:41");
        assert_eq!(texts(at(0.0), false), ("12:00".to_string(), "Thursday, January 1".to_string()));
        assert_eq!(texts(at(13.5 * 3600.0), false).0, "1:30");
        assert_eq!(texts(at(13.5 * 3600.0), true).0, "13:30");
        // 2024-02-29 23:59:59 UTC, a Thursday; a second later it is Friday, March 1
        assert_eq!(texts(at(1_709_251_199.0), true), ("23:59".to_string(), "Thursday, February 29".to_string()));
        assert_eq!(texts(at(1_709_251_200.0), true), ("00:00".to_string(), "Friday, March 1".to_string()));
    }
}
