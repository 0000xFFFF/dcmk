//! `--test` mode: eight different animations plus the channel 0 mosaic.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use opencv::core::{self, Mat, Point, Rect, Scalar, Size, Vector};
use opencv::imgproc::{self, FILLED, FONT_HERSHEY_SIMPLEX, LINE_8};
use opencv::prelude::*;

use super::sleep_unless;
use crate::geom::{CHANNELS, MOSAIC_H, MOSAIC_W, cell_area};

/// Frame rate of a test camera unless --fps says otherwise.
const DEFAULT_FPS: f64 = 25.0;
/// How long each camera moves for in `turns` mode.
pub const TURN_SECS: f64 = 6.0;

#[derive(Clone, Copy, Debug)]
pub struct TestConfig {
    pub width: i32,
    pub height: i32,
    /// Every camera moves at the same time instead of taking turns.
    pub all_move: bool,
}

/// Seconds of animation a camera has played after `t` seconds.
///
/// In turns mode camera 1 moves, then 2, ... then 8, then everything rests for
/// one turn. A resting camera freezes in place, so nothing jumps.
pub fn animation_time(channel: u8, t: f64, all_move: bool) -> f64 {
    if all_move {
        return t;
    }
    let cycle = TURN_SECS * f64::from(CHANNELS + 1);
    let start = TURN_SECS * f64::from(channel - 1);
    (t / cycle).floor() * TURN_SECS + (t % cycle - start).clamp(0.0, TURN_SECS)
}

pub fn run(
    cfg: &TestConfig,
    channel: u8,
    fps: Option<f64>,
    epoch: Instant,
    stop: &AtomicBool,
    publish: impl Fn(Mat),
) {
    let size = if channel == 0 {
        Size::new(MOSAIC_W, MOSAIC_H)
    } else {
        Size::new(cfg.width, cfg.height)
    };
    let result = (|| -> Result<()> {
        let background = background(channel, size)?;
        let period = Duration::from_secs_f64(1.0 / fps.unwrap_or(DEFAULT_FPS));
        let mut next = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            let t = epoch.elapsed().as_secs_f64();
            let mut frame = background.try_clone()?;
            if channel == 0 {
                for ch in 1..=CHANNELS {
                    let c = cell_area(ch);
                    let mut cell = Mat::roi_mut(&mut frame, Rect::new(c.x, c.y, c.w, c.h))?;
                    animate(&mut cell, ch, animation_time(ch, t, cfg.all_move))?;
                }
            } else {
                animate(
                    &mut frame,
                    channel,
                    animation_time(channel, t, cfg.all_move),
                )?;
            }
            publish(frame);
            next += period;
            // Drop frames rather than race to catch up when the machine is slow.
            next = next.max(Instant::now());
            sleep_unless(stop, next.saturating_duration_since(Instant::now()));
        }
        Ok(())
    })();
    if let Err(e) = result {
        eprintln!("test camera {channel}: {e:#}");
    }
}

fn background(channel: u8, size: Size) -> Result<Mat> {
    let black = Mat::new_size_with_default(size, core::CV_8UC3, Scalar::all(0.0))?;
    let mut mat = black;
    if channel == 0 {
        for ch in 1..=CHANNELS {
            let c = cell_area(ch);
            let mut cell = Mat::roi_mut(&mut mat, Rect::new(c.x, c.y, c.w, c.h))?;
            scenery(&mut cell, ch)?;
        }
    } else {
        scenery(&mut mat, channel)?;
    }
    Ok(mat)
}

/// Drawing helper working in 0..1 coordinates, so scenes look the same at any size.
struct Canvas<'a, M> {
    mat: &'a mut M,
    w: f64,
    h: f64,
}

impl<'a, M> Canvas<'a, M>
where
    M: MatTraitConst + core::ToInputOutputArray,
{
    fn new(mat: &'a mut M) -> Self {
        let (w, h) = (f64::from(mat.cols()), f64::from(mat.rows()));
        Canvas { mat, w, h }
    }

    fn pt(&self, x: f64, y: f64) -> Point {
        Point::new((x * self.w).round() as i32, (y * self.h).round() as i32)
    }

    /// A length relative to the frame height.
    fn len(&self, v: f64) -> i32 {
        ((v * self.h).round() as i32).max(1)
    }

    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, color: Scalar) -> Result<()> {
        let (a, b) = (self.pt(x, y), self.pt(x + w, y + h));
        let r = Rect::new(a.x, a.y, (b.x - a.x).max(1), (b.y - a.y).max(1));
        imgproc::rectangle(self.mat, r, color, FILLED, LINE_8, 0)?;
        Ok(())
    }

    fn circle(&mut self, x: f64, y: f64, r: f64, color: Scalar) -> Result<()> {
        let (c, r) = (self.pt(x, y), self.len(r));
        imgproc::circle(self.mat, c, r, color, FILLED, LINE_8, 0)?;
        Ok(())
    }

    fn line(&mut self, a: (f64, f64), b: (f64, f64), thick: f64, color: Scalar) -> Result<()> {
        let (a, b, t) = (self.pt(a.0, a.1), self.pt(b.0, b.1), self.len(thick));
        imgproc::line(self.mat, a, b, color, t, LINE_8, 0)?;
        Ok(())
    }

    fn polygon(&mut self, points: &[(f64, f64)], color: Scalar) -> Result<()> {
        let pts: Vector<Point> = points.iter().map(|&(x, y)| self.pt(x, y)).collect();
        let all = Vector::<Vector<Point>>::from_iter([pts]);
        imgproc::fill_poly_def(self.mat, &all, color)?;
        Ok(())
    }

    fn text(&mut self, text: &str, x: f64, y: f64, height: f64, color: Scalar) -> Result<()> {
        // Hershey simplex is about 22 px tall at scale 1.
        let scale = height * self.h / 22.0;
        let thick = ((scale * 2.0).round() as i32).max(1);
        let org = self.pt(x, y);
        imgproc::put_text(
            self.mat,
            text,
            org,
            FONT_HERSHEY_SIMPLEX,
            scale,
            color,
            thick,
            LINE_8,
            false,
        )?;
        Ok(())
    }
}

fn bgr(b: u8, g: u8, r: u8) -> Scalar {
    Scalar::new(b.into(), g.into(), r.into(), 0.0)
}

/// Triangle wave between `lo` and `hi`, taking `period` seconds there and back.
fn bounce(t: f64, period: f64, lo: f64, hi: f64) -> f64 {
    let p = (t / period).rem_euclid(1.0);
    lo + (hi - lo) * (1.0 - (2.0 * p - 1.0).abs())
}

const NAMES: [&str; CHANNELS as usize] = [
    "BALL", "ROAD", "WALKER", "RADAR", "SNOW", "DOOR", "SWARM", "PENDULUM",
];

fn scenery<M>(mat: &mut M, channel: u8) -> Result<()>
where
    M: MatTraitConst + core::ToInputOutputArray,
{
    let mut c = Canvas::new(mat);
    let base = [
        bgr(60, 40, 30),
        bgr(40, 70, 40),
        bgr(70, 60, 50),
        bgr(20, 35, 15),
        bgr(80, 55, 35),
        bgr(45, 55, 70),
        bgr(55, 35, 55),
        bgr(35, 35, 45),
    ];
    c.rect(0.0, 0.0, 1.0, 1.0, base[usize::from(channel - 1)])?;
    match channel {
        2 => c.rect(0.0, 0.45, 1.0, 0.35, bgr(50, 50, 50))?,
        3 => c.rect(0.0, 0.78, 1.0, 0.22, bgr(60, 80, 90))?,
        4 => {
            for r in [0.12, 0.24, 0.36] {
                let (center, radius) = (c.pt(0.5, 0.55), c.len(r));
                imgproc::circle(c.mat, center, radius, bgr(40, 110, 40), 1, LINE_8, 0)?;
            }
        }
        6 => c.rect(0.32, 0.22, 0.36, 0.7, bgr(20, 20, 25))?,
        8 => c.rect(0.2, 0.18, 0.6, 0.03, bgr(120, 120, 130))?,
        _ => {}
    }
    c.rect(0.0, 0.0, 1.0, 0.002, bgr(150, 150, 150))?;
    c.rect(0.0, 0.0, 0.002, 1.0, bgr(150, 150, 150))?;
    let name = NAMES[usize::from(channel - 1)];
    c.text(
        &format!("CAM {channel}  {name}"),
        0.03,
        0.1,
        0.06,
        bgr(230, 230, 230),
    )
}

fn animate<M>(mat: &mut M, channel: u8, t: f64) -> Result<()>
where
    M: MatTraitConst + core::ToInputOutputArray,
{
    let mut c = Canvas::new(mat);
    match channel {
        // Bouncing ball.
        1 => {
            let (x, y) = (bounce(t, 5.0, 0.12, 0.88), bounce(t, 3.1, 0.25, 0.85));
            c.circle(x, y, 0.09, bgr(0, 140, 255))?;
        }
        // Car driving along a road.
        2 => {
            let x = (t / 4.0 + 0.3).fract() * 0.72 + 0.03;
            c.rect(x, 0.57, 0.22, 0.1, bgr(40, 40, 220))?;
            c.rect(x + 0.05, 0.5, 0.11, 0.08, bgr(60, 60, 235))?;
            c.circle(x + 0.05, 0.68, 0.035, bgr(10, 10, 10))?;
            c.circle(x + 0.17, 0.68, 0.035, bgr(10, 10, 10))?;
        }
        // Stick figure walking back and forth.
        3 => {
            let x = bounce(t, 8.0, 0.15, 0.85);
            let swing = (t * 6.0 + 1.2).sin() * 0.07;
            let skin = bgr(170, 200, 240);
            c.circle(x, 0.38, 0.06, skin)?;
            c.line((x, 0.44), (x, 0.62), 0.025, skin)?;
            c.line((x, 0.62), (x + swing, 0.8), 0.025, skin)?;
            c.line((x, 0.62), (x - swing, 0.8), 0.025, skin)?;
            c.line((x, 0.48), (x - swing, 0.6), 0.02, skin)?;
            c.line((x, 0.48), (x + swing, 0.6), 0.02, skin)?;
        }
        // Radar sweep with a blip.
        4 => {
            let a = t * 1.8;
            let aspect = c.h / c.w;
            let at = |a: f64, r: f64| (0.5 + a.cos() * r * aspect, 0.55 + a.sin() * r);
            c.polygon(
                &[(0.5, 0.55), at(a, 0.36), at(a - 0.45, 0.36)],
                bgr(60, 200, 60),
            )?;
            let (bx, by) = at(a * 0.35, 0.28);
            c.circle(bx, by, 0.03, bgr(180, 255, 180))?;
        }
        // Falling snow.
        5 => {
            for i in 0..24 {
                let f = f64::from(i);
                let x = 0.05 + (f * 0.618).fract() * 0.9;
                let y = 0.15 + (f * 0.377 + t * (0.12 + (f * 0.213).fract() * 0.2)).fract() * 0.8;
                c.circle(x, y, 0.014 + (f * 0.71).fract() * 0.012, bgr(250, 245, 240))?;
            }
        }
        // Sliding door with someone behind it.
        6 => {
            let open = bounce(t, 4.0, 0.0, 1.0);
            let half = 0.18 * (1.0 - open);
            c.circle(0.5, 0.45, 0.07 * open + 0.005, bgr(90, 150, 220))?;
            c.rect(0.32, 0.22, half, 0.7, bgr(50, 100, 160))?;
            c.rect(0.68 - half, 0.22, half, 0.7, bgr(50, 100, 160))?;
        }
        // A swarm circling around a drifting center.
        7 => {
            let (cx, cy) = (bounce(t, 11.0, 0.3, 0.7), bounce(t, 7.0, 0.4, 0.65));
            for i in 0..14 {
                let f = f64::from(i);
                let a = t * (1.0 + (f * 0.31).fract() * 2.0) + f * 2.4;
                let r = 0.05 + (f * 0.53).fract() * 0.14;
                c.circle(
                    cx + a.cos() * r,
                    cy + (a * 1.3).sin() * r,
                    0.022,
                    bgr(80, 230, 250),
                )?;
            }
        }
        // Swinging pendulum.
        _ => {
            let a = (t * 2.2).sin() * 0.85;
            let aspect = c.h / c.w;
            let end = (0.5 + a.sin() * 0.55 * aspect, 0.2 + a.cos() * 0.55);
            c.line((0.5, 0.2), end, 0.012, bgr(200, 200, 200))?;
            c.circle(end.0, end.1, 0.085, bgr(210, 90, 200))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_camera_moves_at_a_time() {
        for step in 0..1200 {
            let t = f64::from(step) * 0.1 + 0.01;
            let moving = (1..=CHANNELS)
                .filter(|&ch| animation_time(ch, t + 0.001, false) > animation_time(ch, t, false))
                .count();
            let resting = t % (TURN_SECS * 9.0) >= TURN_SECS * 8.0;
            assert_eq!(moving, usize::from(!resting), "t={t}");
        }
    }

    #[test]
    fn animations_change_the_picture_at_any_size() {
        for size in [Size::new(1, 1), Size::new(234, 192), Size::new(640, 360)] {
            for ch in 1..=CHANNELS {
                let bg = background(ch, size).unwrap();
                let (mut a, mut b) = (bg.try_clone().unwrap(), bg.try_clone().unwrap());
                animate(&mut a, ch, 0.2).unwrap();
                animate(&mut b, ch, 1.1).unwrap();
                if size.width > 1 {
                    let diff = core::norm2(&a, &b, core::NORM_L1, &core::no_array()).unwrap();
                    assert!(diff > 0.0, "camera {ch} does not move");
                }
            }
        }
    }
}

#[cfg(test)]
mod fps_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn test_camera_honours_the_fps_limit() {
        let stop = AtomicBool::new(false);
        let count = AtomicUsize::new(0);
        let cfg = TestConfig {
            width: 64,
            height: 48,
            all_move: true,
        };
        std::thread::scope(|s| {
            s.spawn(|| {
                run(&cfg, 1, Some(10.0), Instant::now(), &stop, |_| {
                    count.fetch_add(1, Ordering::Relaxed);
                })
            });
            std::thread::sleep(Duration::from_millis(1050));
            stop.store(true, Ordering::Relaxed);
        });
        let n = count.load(Ordering::Relaxed);
        assert!((9..=12).contains(&n), "{n} frames in one second at 10 fps");
    }
}
