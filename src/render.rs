//! Builds the picture that goes on screen.

use std::time::Duration;

use anyhow::Result;
use opencv::core::{self, Mat, Point, Rect, Scalar, Size};
use opencv::imgproc::{self, FILLED, FONT_HERSHEY_SIMPLEX, INTER_LINEAR, LINE_8};
use opencv::prelude::*;

use crate::app::{App, Mode, View};
use crate::frame::{Hub, Slot};
use crate::geom::{Area, CHANNELS, MOSAIC_H, MOSAIC_W, cell_area, mosaic_to_tile};

const MINIMAP_W: i32 = MOSAIC_W / 4;
const MINIMAP_H: i32 = MOSAIC_H / 4;

/// Which camera goes where for a grid mode.
pub fn layout(app_mode: Mode, w: i32, h: i32, current: u8, order: &[u8; 8]) -> Vec<(u8, Area)> {
    // Cell edges are computed from the full size so no pixel rows are left over.
    let tile = |n: i32, col: i32, row: i32, span: i32| {
        let x = |c: i32| c * w / n;
        let y = |r: i32| r * h / n;
        Area::new(
            x(col),
            y(row),
            x(col + span) - x(col),
            y(row + span) - y(row),
        )
    };
    match app_mode {
        Mode::Single => vec![(current, Area::new(0, 0, w, h))],
        Mode::All | Mode::Sort => (0..i32::from(CHANNELS))
            .map(|i| {
                let ch = if app_mode == Mode::All {
                    i as u8 + 1
                } else {
                    order[i as usize]
                };
                (ch, tile(3, i % 3, i / 3, 1))
            })
            .collect(),
        Mode::King | Mode::Top => {
            // Small tiles around the big one: down the right, then the bottom.
            let mut spots = [(3, 0), (3, 1), (3, 2), (0, 3), (1, 3), (2, 3), (3, 3)];
            let (big, rest): (u8, Vec<u8>) = if app_mode == Mode::King {
                (order[0], order[1..].to_vec())
            } else {
                // Top keeps channel order and fills the bottom row right to left.
                spots[3..].reverse();
                (current, (1..=CHANNELS).filter(|&c| c != current).collect())
            };
            std::iter::once((big, tile(4, 0, 0, 3)))
                .chain(
                    rest.into_iter()
                        .zip(spots)
                        .map(|(ch, (c, r))| (ch, tile(4, c, r, 1))),
                )
                .collect()
        }
    }
}

/// Rows of tiles for 1 to 8 cameras.
const MULTI_ROWS: [&[usize]; 8] = [
    &[1],
    &[1, 1],
    &[1, 2],
    &[2, 2],
    &[1, 2, 2],
    &[2, 2, 2],
    &[1, 3, 3],
    &[2, 3, 3],
];

/// Cameras with motion, most motion first (`channels[0]` is top left and
/// gets the larger row when rows differ).
pub fn layout_multi(w: i32, h: i32, channels: &[u8]) -> Vec<(u8, Area)> {
    let n = channels.len().min(MULTI_ROWS.len());
    if n == 0 {
        return Vec::new();
    }
    let rows = MULTI_ROWS[n - 1];
    // A short first row holds the camera with the most motion, so it is taller.
    let weights: Vec<i32> = (0..rows.len())
        .map(|i| {
            if i == 0 && rows.len() > 1 && rows[0] < rows[1] {
                3
            } else {
                2
            }
        })
        .collect();
    let total: i32 = weights.iter().sum();
    let (mut next, mut done) = (0, 0);
    let mut tiles = Vec::new();
    for (r, &cells) in rows.iter().enumerate() {
        let (y0, y1) = (done * h / total, (done + weights[r]) * h / total);
        done += weights[r];
        for c in 0..cells as i32 {
            let n = cells as i32;
            let (x0, x1) = (c * w / n, (c + 1) * w / n);
            tiles.push((channels[next], Area::new(x0, y0, x1 - x0, y1 - y0)));
            next += 1;
        }
    }
    tiles
}

fn color(b: u8, g: u8, r: u8) -> Scalar {
    Scalar::new(b.into(), g.into(), r.into(), 0.0)
}

fn rect(a: Area) -> Rect {
    Rect::new(a.x, a.y, a.w, a.h)
}

fn black(w: i32, h: i32) -> Result<Mat> {
    Ok(Mat::new_size_with_default(
        Size::new(w, h),
        core::CV_8UC3,
        Scalar::all(0.0),
    )?)
}

/// Scales `src` into the `tile` part of `canvas`.
fn blit(src: &impl core::ToInputArray, canvas: &mut Mat, tile: Area) -> Result<()> {
    if tile.w <= 0 || tile.h <= 0 {
        return Ok(());
    }
    let mut dst = Mat::roi_mut(canvas, rect(tile))?;
    let size = Size::new(tile.w, tile.h);
    imgproc::resize(src, &mut dst, size, 0.0, 0.0, INTER_LINEAR)?;
    Ok(())
}

fn text(
    canvas: &mut Mat,
    s: &str,
    org: Point,
    scale: f64,
    thickness: i32,
    c: Scalar,
) -> Result<()> {
    imgproc::put_text(
        canvas,
        s,
        org,
        FONT_HERSHEY_SIMPLEX,
        scale,
        c,
        thickness,
        LINE_8,
        false,
    )?;
    Ok(())
}

/// Error symbol (warning triangle) and a message drawn over the whole tile at
/// 50% opacity: the symbol is painted on a copy that is then blended 1:1 with
/// the untouched feed.
fn frozen_overlay(canvas: &mut Mat, tile: Area, seconds: f64) -> Result<()> {
    if tile.w < 40 || tile.h < 40 {
        return Ok(());
    }
    let mut roi = Mat::roi_mut(canvas, rect(tile))?;
    let base = roi.try_clone()?;
    let mut over = base.try_clone()?;
    let unit = f64::from(tile.w.min(tile.h));
    let cx = tile.w / 2;
    let r = (unit * 0.16) as i32; // half width of the triangle
    let top = tile.h / 2 - (unit * 0.20) as i32;
    let bottom = top + (r as f64 * 1.75) as i32;
    let triangle = core::Vector::<Point>::from_iter([
        Point::new(cx, top),
        Point::new(cx + r, bottom),
        Point::new(cx - r, bottom),
    ]);
    imgproc::fill_convex_poly(&mut over, &triangle, color(0, 0, 230), LINE_8, 0)?;
    // The exclamation mark.
    let bar_w = (r / 6).max(2);
    let bar_top = top + (r as f64 * 0.55) as i32;
    let bar_bottom = top + (r as f64 * 1.15) as i32;
    imgproc::rectangle(
        &mut over,
        Rect::new(cx - bar_w, bar_top, bar_w * 2, bar_bottom - bar_top),
        color(255, 255, 255),
        FILLED,
        LINE_8,
        0,
    )?;
    imgproc::circle(
        &mut over,
        Point::new(cx, bottom - (r as f64 * 0.30) as i32),
        bar_w,
        color(255, 255, 255),
        FILLED,
        LINE_8,
        0,
    )?;
    // The message, centred below the symbol.
    let scale = (unit / 600.0).max(0.4);
    let thickness = ((scale * 2.0) as i32).max(1);
    let mut y = bottom + (unit * 0.08) as i32 + (scale * 24.0) as i32;
    for (line, factor) in [
        ("STREAM FROZEN".to_string(), 1.0),
        (format!("no new frames for {seconds:.1} s"), 0.6),
    ] {
        let s = scale * factor;
        let t = ((s * 2.0) as i32).max(2);
        let mut baseline = 0;
        let size = imgproc::get_text_size(&line, FONT_HERSHEY_SIMPLEX, s, t, &mut baseline)?;
        let org = Point::new((tile.w - size.width) / 2, y);
        text(&mut over, &line, org, s, t, color(255, 255, 255))?;
        y += size.height + (unit * 0.03) as i32 + thickness;
    }
    core::add_weighted(&over, 0.5, &base, 0.5, 0.0, &mut roi, -1)?;
    Ok(())
}

pub struct Renderer {
    pub width: i32,
    pub height: i32,
    /// Cameras are cropped out of channel 0 when their own stream is missing.
    pub low_cpu: bool,
    /// A camera silent for this long is marked as frozen; None turns it off.
    pub frozen_after: Option<Duration>,
}

impl Renderer {
    pub fn render(&self, app: &App, hub: &Hub) -> Result<Mat> {
        let mut canvas = black(self.width, self.height)?;
        let full = Area::new(0, 0, self.width, self.height);
        let tiles = match app.view() {
            View::Detection => {
                match hub.detection.latest() {
                    Some((_, f)) => blit(&*f, &mut canvas, full)?,
                    None => self.placeholder(&mut canvas, full, "waiting for detector")?,
                }
                Vec::new()
            }
            View::Channel(ch) => vec![(ch, full)],
            View::Multi => layout_multi(self.width, self.height, &app.multi_channels()),
            View::Grid(mode) => layout(mode, self.width, self.height, app.current, &app.order),
        };
        for &(ch, tile) in &tiles {
            self.draw_camera(&mut canvas, hub, ch, tile)?;
        }
        self.draw_motion_rect(&mut canvas, app, &tiles)?;
        if app.toggles.minimap {
            self.draw_minimap(&mut canvas, hub)?;
        }
        if app.toggles.info {
            self.draw_info(&mut canvas, app)?;
        }
        if app.toggles.info_line {
            self.draw_status_line(&mut canvas, app)?;
        }
        Ok(canvas)
    }

    fn draw_camera(&self, canvas: &mut Mat, hub: &Hub, ch: u8, tile: Area) -> Result<()> {
        if let Some((_, frame)) = hub.cameras[usize::from(ch)].latest() {
            blit(&*frame, canvas, tile)?;
            return self.mark_if_frozen(canvas, &hub.cameras[usize::from(ch)], tile);
        }
        if self.low_cpu
            && let Some(mosaic) = hub.cameras[0].latest().map(|(_, f)| f)
            && let Some(cell) = crop_cell(mosaic.cols(), mosaic.rows(), ch)
        {
            let crop = Mat::roi(&*mosaic, rect(cell))?;
            blit(&crop, canvas, tile)?;
            return self.mark_if_frozen(canvas, &hub.cameras[0], tile);
        }
        self.placeholder(canvas, tile, &ch.to_string())
    }

    /// Draws the frozen-stream warning when `slot` has not delivered a frame
    /// for `frozen_after`.
    fn mark_if_frozen(&self, canvas: &mut Mat, slot: &Slot, tile: Area) -> Result<()> {
        match (slot.idle(), self.frozen_after) {
            (Some(idle), Some(limit)) if idle >= limit => {
                frozen_overlay(canvas, tile, idle.as_secs_f64())
            }
            _ => Ok(()),
        }
    }

    fn placeholder(&self, canvas: &mut Mat, tile: Area, label: &str) -> Result<()> {
        imgproc::rectangle(canvas, rect(tile), color(255, 255, 255), 1, LINE_8, 0)?;
        let digits = label.len() <= 1;
        let scale = f64::from(tile.h) / if digits { 80.0 } else { 600.0 };
        let thickness = ((scale * 2.0) as i32).max(1);
        let mut baseline = 0;
        let size =
            imgproc::get_text_size(label, FONT_HERSHEY_SIMPLEX, scale, thickness, &mut baseline)?;
        let org = Point::new(
            tile.x + (tile.w - size.width) / 2,
            tile.y + (tile.h + size.height) / 2,
        );
        text(canvas, label, org, scale, thickness, color(255, 255, 255))
    }

    fn draw_motion_rect(&self, canvas: &mut Mat, app: &App, tiles: &[(u8, Area)]) -> Result<()> {
        if !app.toggles.info_rect || !app.motion.sustained {
            return Ok(());
        }
        let Some(region) = app.motion.region else {
            return Ok(());
        };
        let thickness = if self.low_cpu { 1 } else { 2 };
        for &(ch, tile) in tiles.iter().filter(|(ch, _)| *ch == app.current) {
            if let Some(a) = mosaic_to_tile(region, ch, tile) {
                imgproc::rectangle(canvas, rect(a), color(0, 0, 255), thickness, LINE_8, 0)?;
            }
        }
        Ok(())
    }

    fn draw_minimap(&self, canvas: &mut Mat, hub: &Hub) -> Result<()> {
        let Some((_, frame)) = hub.detection.latest() else {
            return Ok(());
        };
        let border = Area::new(10, 10, MINIMAP_W + 4, MINIMAP_H + 4);
        let screen = Area::new(0, 0, self.width, self.height);
        if border.clip(screen) != Some(border) {
            return Ok(()); // Window too small for a minimap.
        }
        imgproc::rectangle(
            canvas,
            rect(border),
            color(255, 255, 255),
            FILLED,
            LINE_8,
            0,
        )?;
        blit(&*frame, canvas, Area::new(12, 12, MINIMAP_W, MINIMAP_H))
    }

    fn draw_info(&self, canvas: &mut Mat, app: &App) -> Result<()> {
        let t = &app.toggles;
        let yn = |b: bool| if b { "Yes" } else { "No" };
        let lines = [
            format!("Info (i/PAGE UP): {}", yn(t.info)),
            format!("Display Mode (up/down,n,a,s,k,j): {}", app.mode as i32),
            format!(
                "Motion (m/* ; l//): {} ; {}",
                yn(t.motion),
                yn(t.zoom_largest)
            ),
            format!(
                "Minimap (o/PAGE DOWN ; 0): {} ; {}",
                yn(t.minimap),
                yn(t.minimap_full)
            ),
            format!(
                "Motion Detected: {} {}",
                yn(app.motion.detected),
                yn(app.motion.sustained)
            ),
            format!("Channel (num): {}", app.current),
            format!("Fullscreen (f/+): {}", yn(t.fullscreen)),
            format!("Tour (t/.): {}", yn(t.tour)),
            format!("Alarm (d/ENTER): {}", yn(t.alarm)),
            "Reset (r/BACKSPACE)".to_string(),
        ];
        for (i, line) in lines.iter().enumerate() {
            let org = Point::new(10, 200 + i as i32 * 35);
            // Dark outline keeps the text readable on bright video.
            text(canvas, line, org, 0.8, 5, color(0, 0, 0))?;
            text(canvas, line, org, 0.8, 2, color(255, 255, 255))?;
        }
        Ok(())
    }

    /// One pixel frame: red = motion, yellow = linger, orange progress = tour.
    fn draw_status_line(&self, canvas: &mut Mat, app: &App) -> Result<()> {
        let (w, h) = (self.width - 1, self.height - 1);
        let full = Rect::new(0, 0, self.width, self.height);
        let border = if app.motion.sustained {
            color(0, 0, 255)
        } else if app.motion.lingering() {
            color(0, 255, 255)
        } else {
            color(0, 0, 0)
        };
        imgproc::rectangle(canvas, full, border, 1, LINE_8, 0)?;
        if app.motion.sustained || app.motion.lingering() {
            return Ok(());
        }
        if let Some(since) = app.tour_since {
            let p = (since.elapsed().as_secs_f64() / app.tour_interval.as_secs_f64()).min(1.0);
            let (px, py) = ((p * f64::from(w)) as i32, (p * f64::from(h)) as i32);
            let orange = color(0, 165, 255);
            for (a, b) in [
                ((0, 0), (px, 0)),
                ((w, 0), (w, py)),
                ((w, h), (w - px, h)),
                ((0, h), (0, h - py)),
            ] {
                let (a, b) = (Point::new(a.0, a.1), Point::new(b.0, b.1));
                imgproc::line(canvas, a, b, orange, 1, LINE_8, 0)?;
            }
        }
        Ok(())
    }
}

/// The part of a mosaic frame (of any size) that shows `ch`.
fn crop_cell(width: i32, height: i32, ch: u8) -> Option<Area> {
    let cell = cell_area(ch);
    let x = |v: i32| v * width / MOSAIC_W;
    let y = |v: i32| v * height / MOSAIC_H;
    Area::new(
        x(cell.x),
        y(cell.y),
        x(cell.x + cell.w) - x(cell.x),
        y(cell.y + cell.h) - y(cell.y),
    )
    .clip(Area::new(0, 0, width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Action, tests::app};

    #[test]
    fn layouts_show_each_camera_once_without_overlap() {
        let order = [5, 2, 1, 3, 4, 6, 7, 8];
        for mode in [Mode::All, Mode::Sort, Mode::King, Mode::Top] {
            let tiles = layout(mode, 1921, 1079, 5, &order);
            let mut seen: Vec<u8> = tiles.iter().map(|t| t.0).collect();
            seen.sort_unstable();
            assert_eq!(seen, [1, 2, 3, 4, 5, 6, 7, 8], "{mode:?}");
            for (i, (_, a)) in tiles.iter().enumerate() {
                assert!(a.x + a.w <= 1921 && a.y + a.h <= 1079);
                for (_, b) in &tiles[i + 1..] {
                    assert_eq!(a.clip(*b), None, "{mode:?} overlap");
                }
            }
        }
    }

    #[test]
    fn multi_layouts_fill_the_screen_in_rank_order() {
        let chans = [6u8, 2, 8, 1, 3, 4, 5, 7];
        for n in 1..=8 {
            let tiles = layout_multi(1921, 1079, &chans[..n]);
            assert_eq!(tiles.iter().map(|t| t.0).collect::<Vec<_>>(), chans[..n]);
            let covered: i64 = tiles
                .iter()
                .map(|(_, a)| i64::from(a.w) * i64::from(a.h))
                .sum();
            assert_eq!(covered, 1921 * 1079, "n={n} leaves gaps");
            for (i, (_, a)) in tiles.iter().enumerate() {
                for (_, b) in &tiles[i + 1..] {
                    assert_eq!(a.clip(*b), None);
                }
            }
        }
        let three = layout_multi(900, 600, &chans[..3]);
        assert_eq!(three[0].1, Area::new(0, 0, 900, 360));
        assert_eq!((three[1].1.y, three[2].1.x), (360, 450));
        assert!(layout_multi(10, 10, &[]).is_empty());
    }

    #[test]
    fn king_and_top_match_the_original_positions() {
        let order = [5, 1, 2, 3, 4, 6, 7, 8];
        let at = |mode| {
            layout(mode, 400, 400, 5, &order)
                .into_iter()
                .map(|(c, a)| (c, a.x / 100, a.y / 100))
                .collect::<Vec<_>>()
        };
        assert_eq!(at(Mode::King)[..2], [(5, 0, 0), (1, 3, 0)]);
        assert_eq!(at(Mode::King)[4], (4, 0, 3));
        assert_eq!(at(Mode::Top)[4], (4, 3, 3));
        assert_eq!(at(Mode::Top)[7], (8, 0, 3));
    }

    #[test]
    fn overlays_are_actually_drawn() {
        let hub = Hub::default();
        hub.detection.publish(
            Mat::new_size_with_default(
                Size::new(MOSAIC_W, MOSAIC_H),
                core::CV_8UC3,
                Scalar::new(255.0, 0.0, 255.0, 0.0),
            )
            .unwrap(),
        );
        let r = Renderer {
            width: 800,
            height: 600,
            low_cpu: false,
            frozen_after: Some(Duration::from_secs(2)),
        };
        let mut a = app();
        a.apply(Action::SetMode(Mode::All));
        let plain = r.render(&a, &hub).unwrap();
        a.apply(Action::ToggleMinimap);
        let with_map = r.render(&a, &hub).unwrap();
        let px = |m: &Mat| *m.at_2d::<core::Vec3b>(50, 50).unwrap();
        assert_eq!(px(&with_map).0, [255, 0, 255]);
        assert_ne!(px(&plain).0, px(&with_map).0);
        a.apply(Action::ToggleInfo);
        let with_info = r.render(&a, &hub).unwrap();
        let diff = core::norm2(&with_map, &with_info, core::NORM_L1, &core::no_array()).unwrap();
        assert!(diff > 0.0);
    }

    #[test]
    fn frozen_stream_gets_a_half_transparent_warning() {
        let hub = Hub::default();
        let feed = || {
            Mat::new_size_with_default(
                Size::new(704, 576),
                core::CV_8UC3,
                Scalar::new(0.0, 200.0, 0.0, 0.0),
            )
            .unwrap()
        };
        hub.cameras[1].publish(feed());
        let r = Renderer {
            width: 800,
            height: 600,
            low_cpu: false,
            frozen_after: Some(Duration::from_secs(2)),
        };
        let mut a = app();
        a.apply(Action::SetMode(Mode::Single));
        a.current = 1;
        let live = r.render(&a, &hub).unwrap();
        hub.cameras[1].backdate(Duration::from_secs(5));
        // Switched off: nothing is drawn however long the feed is silent.
        let off = Renderer {
            frozen_after: None,
            ..r
        };
        let same = r.render(&a, &hub).unwrap();
        let unmarked = off.render(&a, &hub).unwrap();
        let d = core::norm2(&live, &unmarked, core::NORM_L1, &core::no_array()).unwrap();
        assert_eq!(d, 0.0);
        let _ = same;
        let frozen = r.render(&a, &hub).unwrap();
        let diff = core::norm2(&live, &frozen, core::NORM_L1, &core::no_array()).unwrap();
        assert!(diff > 0.0, "warning not drawn");
        // The warning is half transparent: the feed still shows through in
        // the middle of the triangle's red (0,0,230 over 0,200,0 -> g 100).
        let mut seen_blend = false;
        for y in 0..600 {
            for x in 0..800 {
                let p = frozen.at_2d::<core::Vec3b>(y, x).unwrap().0;
                if p == [0, 100, 115] {
                    seen_blend = true;
                }
            }
        }
        assert!(seen_blend, "symbol is not blended at 50%");
    }

    #[test]
    fn crops_follow_the_mosaic_size() {
        assert_eq!(crop_cell(704, 576, 5), Some(cell_area(5)));
        assert_eq!(crop_cell(1408, 1152, 2), Some(Area::new(468, 0, 468, 384)));
        assert_eq!(crop_cell(704, 480, 8), Some(Area::new(234, 320, 234, 160)));
    }

    #[test]
    fn tiny_screens_and_every_view_render() {
        let hub = Hub::default();
        let mut a = app();
        a.apply(Action::ToggleMinimap);
        a.apply(Action::ToggleInfo);
        for (w, h) in [(1, 1), (7, 5), (320, 200)] {
            let r = Renderer {
                width: w,
                height: h,
                low_cpu: true,
                frozen_after: None,
            };
            for m in 0..5 {
                a.apply(Action::SetMode(Mode::from_index(m)));
                r.render(&a, &hub).unwrap();
            }
        }
    }
}
