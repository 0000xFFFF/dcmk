//! Pure geometry: channel 0 mosaic mapping, polygons and the text formats used
//! for ignore contours, alarm pixels and the focus area.

use anyhow::{Context, Result, bail};

/// Size of the channel 0 mosaic (PAL).
pub const MOSAIC_W: i32 = 704;
pub const MOSAIC_H: i32 = 576;
/// Size of one camera cell inside the 3x3 mosaic.
pub const CELL_W: i32 = MOSAIC_W / 3;
pub const CELL_H: i32 = MOSAIC_H / 3;
pub const CHANNELS: u8 = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pt {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Area {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// The part of `self` that lies inside `bounds`, if any.
    pub fn clip(self, bounds: Area) -> Option<Area> {
        let x0 = self.x.max(bounds.x);
        let y0 = self.y.max(bounds.y);
        let x1 = self.x.saturating_add(self.w).min(bounds.x + bounds.w);
        let y1 = self.y.saturating_add(self.h).min(bounds.y + bounds.h);
        (x1 > x0 && y1 > y0).then(|| Area::new(x0, y0, x1 - x0, y1 - y0))
    }
}

/// Where camera `channel` (1-8) sits inside the channel 0 mosaic.
pub fn cell_area(channel: u8) -> Area {
    let i = i32::from(channel.clamp(1, CHANNELS)) - 1;
    Area::new((i % 3) * CELL_W, (i / 3) * CELL_H, CELL_W, CELL_H)
}

/// Which camera a mosaic position belongs to. The empty ninth cell counts as 8.
pub fn channel_at(x: i32, y: i32) -> u8 {
    let col = (x * 3 / MOSAIC_W).clamp(0, 2);
    let row = (y * 3 / MOSAIC_H).clamp(0, 2);
    (row * 3 + col + 1).min(i32::from(CHANNELS)) as u8
}

/// Maps a rectangle found in the mosaic onto the tile that shows `channel`.
pub fn mosaic_to_tile(region: Area, channel: u8, tile: Area) -> Option<Area> {
    let cell = cell_area(channel);
    let sx = f64::from(tile.w) / f64::from(cell.w);
    let sy = f64::from(tile.h) / f64::from(cell.h);
    Area::new(
        tile.x + (f64::from(region.x - cell.x) * sx) as i32,
        tile.y + (f64::from(region.y - cell.y) * sy) as i32,
        (f64::from(region.w) * sx) as i32,
        (f64::from(region.h) * sy) as i32,
    )
    .clip(tile)
}

pub fn contour_area(points: &[Pt]) -> f64 {
    let twice: i64 = edges(points)
        .map(|(a, b)| i64::from(a.x) * i64::from(b.y) - i64::from(b.x) * i64::from(a.y))
        .sum();
    twice.abs() as f64 / 2.0
}

/// Smallest upright rectangle containing every point (inclusive, like OpenCV).
pub fn bounding_area(points: &[Pt]) -> Area {
    let Some(first) = points.first() else {
        return Area::default();
    };
    let (mut min, mut max) = (*first, *first);
    for p in points {
        min = Pt {
            x: min.x.min(p.x),
            y: min.y.min(p.y),
        };
        max = Pt {
            x: max.x.max(p.x),
            y: max.y.max(p.y),
        };
    }
    Area::new(min.x, min.y, max.x - min.x + 1, max.y - min.y + 1)
}

/// True when `p` is inside the polygon or on its outline.
pub fn point_in_polygon(points: &[Pt], p: Pt) -> bool {
    let mut inside = false;
    for (a, b) in edges(points) {
        let cross = i64::from(b.x - a.x) * i64::from(p.y - a.y)
            - i64::from(b.y - a.y) * i64::from(p.x - a.x);
        let in_box = p.x >= a.x.min(b.x)
            && p.x <= a.x.max(b.x)
            && p.y >= a.y.min(b.y)
            && p.y <= a.y.max(b.y);
        if cross == 0 && in_box {
            return true;
        }
        // Ray cast towards +x.
        if (a.y > p.y) != (b.y > p.y) && (cross > 0) == (b.y > a.y) {
            inside = !inside;
        }
    }
    inside
}

fn edges(points: &[Pt]) -> impl Iterator<Item = (Pt, Pt)> + '_ {
    points
        .iter()
        .copied()
        .zip(points.iter().copied().cycle().skip(1))
}

fn parse_pair(text: &str) -> Result<(i32, i32)> {
    let (a, b) = text
        .split_once('x')
        .with_context(|| format!("expected <number>x<number>, got '{text}'"))?;
    let num = |s: &str| -> Result<i32> {
        let v: i32 = s
            .parse()
            .with_context(|| format!("bad number in '{text}'"))?;
        // Keeps later arithmetic far away from overflow.
        if !(-100_000..=100_000).contains(&v) {
            bail!("number out of range in '{text}'");
        }
        Ok(v)
    };
    Ok((num(a)?, num(b)?))
}

/// "XxY XxY ..." separated by whitespace.
pub fn parse_points(text: &str) -> Result<Vec<Pt>> {
    text.split_whitespace()
        .map(|t| parse_pair(t).map(|(x, y)| Pt { x, y }))
        .collect()
}

/// Contours separated by ',' (command line) or new lines (file).
pub fn parse_contours(text: &str) -> Result<Vec<Vec<Pt>>> {
    let mut contours = Vec::new();
    for part in text.split([',', '\n']) {
        let points = parse_points(part)?;
        if !points.is_empty() {
            contours.push(points);
        }
    }
    Ok(contours)
}

/// "XxY WxH"
pub fn parse_area(text: &str) -> Result<Area> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    let [pos, size] = parts.as_slice() else {
        bail!("expected \"<x>x<y> <w>x<h>\", got '{text}'");
    };
    let (x, y) = parse_pair(pos)?;
    let (w, h) = parse_pair(size)?;
    if w <= 0 || h <= 0 {
        bail!("area width and height must be positive");
    }
    Ok(Area::new(x, y, w, h))
}

pub fn format_points(points: &[Pt]) -> String {
    let parts: Vec<String> = points.iter().map(|p| format!("{}x{}", p.x, p.y)).collect();
    parts.join(" ")
}

pub fn format_contours(contours: &[Vec<Pt>]) -> String {
    let parts: Vec<String> = contours.iter().map(|c| format_points(c)).collect();
    parts.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cell_center_maps_to_its_channel() {
        for ch in 1..=CHANNELS {
            let c = cell_area(ch);
            assert_eq!(channel_at(c.x + c.w / 2, c.y + c.h / 2), ch);
        }
        assert_eq!(channel_at(MOSAIC_W - 1, MOSAIC_H - 1), 8);
        assert_eq!(channel_at(-5, -5), 1);
    }

    #[test]
    fn region_scales_and_clips_to_tile() {
        let tile = Area::new(100, 100, CELL_W * 2, CELL_H * 2);
        let c = cell_area(5);
        let r = mosaic_to_tile(Area::new(c.x + 10, c.y + 20, 30, 40), 5, tile).unwrap();
        assert_eq!(r, Area::new(120, 140, 60, 80));
        assert_eq!(mosaic_to_tile(Area::new(0, 0, 10, 10), 5, tile), None);
    }

    #[test]
    fn polygon_helpers() {
        let sq = parse_points("0x0 10x0 10x10 0x10").unwrap();
        assert_eq!(contour_area(&sq), 100.0);
        assert_eq!(bounding_area(&sq), Area::new(0, 0, 11, 11));
        assert!(point_in_polygon(&sq, Pt { x: 5, y: 5 }));
        assert!(point_in_polygon(&sq, Pt { x: 10, y: 5 }));
        assert!(point_in_polygon(&sq, Pt { x: 0, y: 0 }));
        assert!(!point_in_polygon(&sq, Pt { x: 11, y: 5 }));
        assert!(!point_in_polygon(&sq, Pt { x: -1, y: 0 }));
        // Concave "U": the notch is outside.
        let u = parse_points("0x0 3x0 3x8 7x8 7x0 10x0 10x10 0x10").unwrap();
        assert!(!point_in_polygon(&u, Pt { x: 5, y: 4 }));
        assert!(point_in_polygon(&u, Pt { x: 1, y: 4 }));
    }

    #[test]
    fn parsing_round_trips_and_rejects_garbage() {
        let c = parse_contours("1x2 3x4,5x6 7x8\n9x10\n\n").unwrap();
        assert_eq!(c.len(), 3);
        assert_eq!(format_contours(&c), "1x2 3x4,5x6 7x8,9x10");
        assert!(parse_points("1x").is_err());
        assert!(parse_points("abc").is_err());
        assert!(parse_points("9999999x1").is_err());
        assert_eq!(parse_area("1x2 3x4").unwrap(), Area::new(1, 2, 3, 4));
        assert!(parse_area("1x2 0x4").is_err());
        assert!(parse_area("1x2").is_err());
    }
}
