//! Motion detection on one frame: ignore areas, KNN background subtraction,
//! contours, and the alarm pixel check.

use anyhow::Result;
use opencv::core::{Mat, Point, Ptr, Rect, Scalar, Vec3b, Vector};
use opencv::imgproc::{self, LINE_8};
use opencv::prelude::*;
use opencv::video::{self, BackgroundSubtractorKNN};

use crate::geom::{Area, CELL_H, CELL_W, Pt, bounding_area, contour_area, point_in_polygon};

#[derive(Clone, Debug, Default)]
pub struct DetectorConfig {
    pub min_area: i32,
    pub min_rect_area: i32,
    /// `None` when ignoring is switched off.
    pub ignore: Option<(Vec<Vec<Pt>>, Vec<Pt>)>,
    /// Empty when alarm pixels are switched off.
    pub alarm: Vec<Pt>,
    /// Draw contours and rectangles onto the returned frame.
    pub draw: bool,
}

pub struct Detection {
    /// The input with ignore areas blacked out and debug drawings added.
    pub frame: Mat,
    /// Bounding box of the largest moving thing (the app derives it from `regions`; kept for tests).
    #[allow(dead_code)]
    pub region: Option<Area>,
    /// Every moving thing that passed the size filters.
    pub regions: Vec<Area>,
    pub alarm: bool,
}

pub struct Detector {
    subtractor: Ptr<BackgroundSubtractorKNN>,
    frames: u64,
}

/// The first frames only teach the background model; without this the whole
/// picture counts as motion at startup.
const WARMUP_FRAMES: u64 = 10;

fn color(b: u8, g: u8, r: u8) -> Scalar {
    Scalar::new(b.into(), g.into(), r.into(), 0.0)
}

fn cv_points(points: &[Pt]) -> Vector<Point> {
    points.iter().map(|p| Point::new(p.x, p.y)).collect()
}

impl Detector {
    pub fn new() -> Result<Detector> {
        Ok(Detector {
            subtractor: video::create_background_subtractor_knn(20, 400.0, true)?,
            frames: 0,
        })
    }

    pub fn process(&mut self, mut frame: Mat, cfg: &DetectorConfig) -> Result<Detection> {
        if let Some((contours, draft)) = &cfg.ignore {
            if !draft.is_empty() {
                let outline = Vector::<Vector<Point>>::from_iter([cv_points(draft)]);
                imgproc::polylines(&mut frame, &outline, false, color(0, 0, 0), 1, LINE_8, 0)?;
            }
            let filled: Vector<Vector<Point>> = contours
                .iter()
                .filter(|c| !c.is_empty())
                .map(|c| cv_points(c))
                .collect();
            if !filled.is_empty() {
                imgproc::fill_poly_def(&mut frame, &filled, color(0, 0, 0))?;
            }
        }

        let mut mask = Mat::default();
        self.subtractor.apply_def(&frame, &mut mask)?;
        // Shadows are marked 127; keep only definite foreground.
        let mut binary = Mat::default();
        imgproc::threshold(&mask, &mut binary, 128.0, 255.0, imgproc::THRESH_BINARY)?;
        let mut contours = Vector::<Vector<Point>>::new();
        imgproc::find_contours_def(
            &binary,
            &mut contours,
            imgproc::RETR_EXTERNAL,
            imgproc::CHAIN_APPROX_SIMPLE,
        )?;

        self.frames += 1;
        if self.frames <= WARMUP_FRAMES {
            contours.clear();
        }

        let mut largest: Option<(i64, Area, Vec<Pt>)> = None;
        let mut accepted = Vec::new();
        for contour in &contours {
            let points: Vec<Pt> = contour.iter().map(|p| Pt { x: p.x, y: p.y }).collect();
            if contour_area(&points) < f64::from(cfg.min_area) {
                continue;
            }
            let rect = bounding_area(&points);
            let area = i64::from(rect.w) * i64::from(rect.h);
            if area < i64::from(cfg.min_rect_area) {
                continue;
            }
            accepted.push(rect);
            if largest.as_ref().is_none_or(|l| area > l.0) {
                largest = Some((area, rect, points));
            }
        }

        if cfg.draw {
            imgproc::polylines(&mut frame, &contours, true, color(255, 0, 0), 1, LINE_8, 0)?;
            for r in &accepted {
                draw_rect(&mut frame, *r, color(0, 255, 0), 1)?;
            }
            if let Some((_, r, _)) = &largest {
                draw_rect(&mut frame, *r, color(0, 0, 255), 2)?;
            }
        }

        // Alarm pixels only react to objects smaller than one camera cell, which
        // filters out whole-picture changes such as lighting.
        let small = largest
            .as_ref()
            .is_none_or(|(_, r, _)| r.w < CELL_W && r.h < CELL_H);
        let mut alarm = false;
        if small {
            for &p in &cfg.alarm {
                if p.x < 0 || p.y < 0 || p.x >= frame.cols() || p.y >= frame.rows() {
                    continue;
                }
                *frame.at_2d_mut::<Vec3b>(p.y, p.x)? = Vec3b::from([0, 0, 255]);
                if let Some((_, _, contour)) = &largest {
                    alarm |= point_in_polygon(contour, p);
                }
            }
        }

        Ok(Detection {
            frame,
            region: largest.map(|(_, r, _)| r),
            regions: accepted,
            alarm,
        })
    }
}

fn draw_rect(frame: &mut Mat, a: Area, color: Scalar, thickness: i32) -> Result<()> {
    let r = Rect::new(a.x, a.y, a.w, a.h);
    imgproc::rectangle(frame, r, color, thickness, LINE_8, 0)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{MOSAIC_H, MOSAIC_W, cell_area, channel_at, parse_points};
    use opencv::core::{CV_8UC3, Size};

    fn scene(square: Option<Area>) -> Mat {
        let mut m =
            Mat::new_size_with_default(Size::new(MOSAIC_W, MOSAIC_H), CV_8UC3, Scalar::all(30.0))
                .unwrap();
        if let Some(a) = square {
            draw_rect(&mut m, a, color(255, 255, 255), -1).unwrap();
        }
        m
    }

    fn warmed_up(cfg: &DetectorConfig) -> Detector {
        let mut d = Detector::new().unwrap();
        for _ in 0..30 {
            assert!(d.process(scene(None), cfg).unwrap().region.is_none());
        }
        d
    }

    fn square_in(ch: u8) -> Area {
        let c = cell_area(ch);
        Area::new(c.x + 60, c.y + 50, 40, 40)
    }

    #[test]
    fn finds_motion_in_the_right_channel() {
        let cfg = DetectorConfig {
            min_area: 10,
            draw: true,
            ..Default::default()
        };
        for ch in 1..=8 {
            let mut d = warmed_up(&cfg);
            let r = d
                .process(scene(Some(square_in(ch))), &cfg)
                .unwrap()
                .region
                .expect("motion");
            assert_eq!(channel_at(r.x + r.w / 2, r.y + r.h / 2), ch);
        }
    }

    #[test]
    fn ignored_area_hides_motion() {
        let cfg = DetectorConfig {
            min_area: 10,
            ignore: Some((
                vec![parse_points("0x0 233x0 233x191 0x191").unwrap()],
                vec![],
            )),
            ..Default::default()
        };
        let mut d = warmed_up(&cfg);
        let out = d.process(scene(Some(square_in(1))), &cfg).unwrap();
        assert!(out.region.is_none());
    }

    #[test]
    fn alarm_fires_only_inside_the_moving_object() {
        let inside = square_in(2);
        let hit = Pt {
            x: inside.x + 20,
            y: inside.y + 20,
        };
        for (pixel, expected) in [(hit, true), (Pt { x: 5, y: 5 }, false)] {
            // Out of range pixels must be skipped, not crash.
            let cfg = DetectorConfig {
                min_area: 10,
                alarm: vec![pixel, Pt { x: -1, y: 0 }, Pt { x: 5000, y: 5000 }],
                ..Default::default()
            };
            let mut d = warmed_up(&cfg);
            let out = d.process(scene(Some(inside)), &cfg).unwrap();
            assert_eq!(out.alarm, expected);
        }
    }
}
