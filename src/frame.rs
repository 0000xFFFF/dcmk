//! "Latest frame wins" hand-off between threads. Published frames are immutable
//! and shared through `Arc`, so readers never copy or see a half written image.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use opencv::core::Mat;

use crate::geom::CHANNELS;

pub type Frame = Arc<Mat>;

/// Locks even if another thread panicked while holding the lock.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct Inner {
    seq: u64,
    frame: Option<Frame>,
    last: Option<Instant>,
    interval: f64,
}

#[derive(Default)]
pub struct Slot(Mutex<Inner>);

impl Slot {
    pub fn publish(&self, mat: Mat) {
        self.publish_unless(mat, &AtomicBool::new(false));
    }

    /// Publishes unless `cancelled` is set. It is read under the lock, so a
    /// `clear` that follows setting it cannot be undone by a late frame.
    pub fn publish_unless(&self, mat: Mat, cancelled: &AtomicBool) {
        let now = Instant::now();
        let mut s = lock(&self.0);
        if cancelled.load(Ordering::Relaxed) {
            return;
        }
        if let Some(last) = s.last {
            let dt = now.duration_since(last).as_secs_f64();
            s.interval = if s.interval == 0.0 {
                dt
            } else {
                s.interval * 0.9 + dt * 0.1
            };
        }
        s.last = Some(now);
        s.seq += 1;
        s.frame = Some(Arc::new(mat));
    }

    /// The newest frame with its sequence number.
    pub fn latest(&self) -> Option<(u64, Frame)> {
        let s = lock(&self.0);
        s.frame.clone().map(|f| (s.seq, f))
    }

    pub fn clear(&self) {
        let mut s = lock(&self.0);
        s.frame = None;
        s.last = None;
        s.interval = 0.0;
    }

    /// Time since the newest frame arrived; None when there is no frame.
    pub fn idle(&self) -> Option<std::time::Duration> {
        let s = lock(&self.0);
        s.frame.as_ref().and(s.last).map(|t| t.elapsed())
    }

    /// Test helper: pretend the newest frame arrived `by` ago.
    #[cfg(test)]
    pub fn backdate(&self, by: std::time::Duration) {
        let mut s = lock(&self.0);
        s.last = s.last.and_then(|t| t.checked_sub(by));
    }

    /// Measured publish rate, if at least two frames have arrived.
    pub fn fps(&self) -> Option<f64> {
        let s = lock(&self.0);
        (s.interval > 0.0).then(|| 1.0 / s.interval)
    }
}

/// Every stream in the program. Index 0 is the mosaic, 1-8 are the cameras.
#[derive(Default)]
pub struct Hub {
    pub cameras: [Slot; CHANNELS as usize + 1],
    pub detection: Slot,
    pub view: Slot,
}
