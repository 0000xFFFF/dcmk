//! The motion thread: takes frames, runs the detector, updates the state.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use opencv::core::{Mat, Rect, Size};
use opencv::imgproc::{self, INTER_LINEAR};
use opencv::prelude::*;

use crate::app::App;
use crate::frame::{Hub, lock};
use crate::geom::{Area, MOSAIC_H, MOSAIC_W};
use crate::motion::{Detector, DetectorConfig};
use crate::sound::Sound;
use crate::source::sleep_unless;

/// Without a new frame for this long, there is no motion to report.
const NO_SIGNAL: Duration = Duration::from_secs(1);

pub struct DetectSettings {
    pub min_area: i32,
    pub min_rect_area: i32,
    /// Detection frame size in focus mode.
    pub screen: (i32, i32),
    pub focus_area: Option<Area>,
    pub focus_sound: bool,
    pub pause: Option<Duration>,
}

/// The picture the detector works on: the mosaic scaled to its standard size,
/// or in focus mode the chosen camera (area) scaled to the screen.
fn prepare(source: &Mat, focus: bool, settings: &DetectSettings) -> Result<Mat> {
    let (w, h) = if focus {
        settings.screen
    } else {
        (MOSAIC_W, MOSAIC_H)
    };
    let bounds = Area::new(0, 0, source.cols(), source.rows());
    let area = match settings.focus_area.filter(|_| focus) {
        // An area outside the picture falls back to the whole picture.
        Some(a) => a.clip(bounds).unwrap_or(bounds),
        None => bounds,
    };
    let cropped = Mat::roi(source, Rect::new(area.x, area.y, area.w, area.h))?;
    let mut out = Mat::default();
    if (area.w, area.h) == (w, h) {
        cropped.copy_to(&mut out)?;
    } else {
        imgproc::resize(&cropped, &mut out, Size::new(w, h), 0.0, 0.0, INTER_LINEAR)?;
    }
    Ok(out)
}

pub fn run(
    settings: DetectSettings,
    app: &Mutex<App>,
    hub: &Arc<Hub>,
    stop: &AtomicBool,
) -> Result<()> {
    let sound = Sound::new();
    let mut detector = Detector::new()?;
    let mut seen = 0;
    let mut last_frame = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let (enabled, focus, cfg) = {
            let a = lock(app);
            let t = &a.toggles;
            let cfg = DetectorConfig {
                min_area: settings.min_area,
                min_rect_area: settings.min_rect_area,
                ignore: t.ignore.then(|| (a.ignore.clone(), a.ignore_draft.clone())),
                alarm: if t.alarm { a.alarm.clone() } else { Vec::new() },
                draw: t.info_rect && (t.minimap || t.minimap_full),
            };
            (t.motion, a.focus, cfg)
        };
        let channel = usize::from(focus.unwrap_or(0));
        let Some((seq, source)) = hub.cameras[channel].latest().filter(|(s, _)| *s != seen) else {
            // A stopped stream must not leave "motion" switched on forever.
            if last_frame.elapsed() >= NO_SIGNAL {
                lock(app).on_regions(Instant::now(), &[]);
            }
            std::thread::sleep(Duration::from_millis(3));
            continue;
        };
        seen = seq;
        last_frame = Instant::now();
        let frame = prepare(&source, focus.is_some(), &settings)?;
        if enabled {
            let result = detector.process(frame, &cfg)?;
            hub.detection.publish(result.frame);
            let mut a = lock(app);
            a.on_regions(Instant::now(), &result.regions);
            // The switches may have changed while the frame was processed.
            let alarm = result.alarm && a.toggles.alarm;
            let focus_alert = settings.focus_sound && focus.is_some() && a.motion.sustained;
            if a.toggles.motion && (alarm || focus_alert) {
                sound.play();
            }
        } else {
            hub.detection.publish(frame);
        }
        if let Some(pause) = settings.pause {
            sleep_unless(stop, pause);
        }
    }
    Ok(())
}
