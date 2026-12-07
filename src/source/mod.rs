//! Camera readers. Each one is a thread that publishes into its `Slot`, so the
//! rest of the program cannot tell a real camera from a test animation.

mod rtsp;
mod synthetic;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::frame::Hub;
use crate::geom::CHANNELS;
pub use rtsp::RtspConfig;
pub use synthetic::TestConfig;

#[derive(Clone)]
pub enum SourceKind {
    Test(TestConfig),
    Rtsp(RtspConfig),
}

struct Reader {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    started: Instant,
}

const RESTART_AFTER: Duration = Duration::from_secs(5);

pub struct Sources {
    kind: SourceKind,
    hub: Arc<Hub>,
    epoch: Instant,
    readers: [Option<Reader>; CHANNELS as usize + 1],
    /// Readers that were told to stop and are still shutting down.
    retired: Vec<JoinHandle<()>>,
}

impl Sources {
    pub fn new(kind: SourceKind, hub: Arc<Hub>) -> Sources {
        Sources {
            kind,
            hub,
            epoch: Instant::now(),
            readers: Default::default(),
            retired: Vec::new(),
        }
    }

    /// Starts and stops readers so that exactly the `wanted` channels run.
    /// Never blocks.
    pub fn set_active(&mut self, wanted: [bool; CHANNELS as usize + 1]) {
        for (ch, want) in wanted.into_iter().enumerate() {
            // A reader only ends by itself if something went wrong in it.
            if self.readers[ch]
                .as_ref()
                .is_some_and(|r| r.thread.is_finished() && r.started.elapsed() >= RESTART_AFTER)
            {
                self.readers[ch] = None;
            }
            match (want, self.readers[ch].is_some()) {
                (true, false) => self.readers[ch] = Some(self.start(ch as u8)),
                (false, true) => {
                    if let Some(r) = self.readers[ch].take() {
                        r.stop.store(true, Ordering::Relaxed);
                        self.retired.push(r.thread);
                        self.hub.cameras[ch].clear();
                    }
                }
                _ => {}
            }
        }
        self.retired.retain(|t| !t.is_finished());
    }

    fn start(&self, channel: u8) -> Reader {
        let stop = Arc::new(AtomicBool::new(false));
        let (kind, hub, flag, epoch) = (
            self.kind.clone(),
            self.hub.clone(),
            stop.clone(),
            self.epoch,
        );
        let thread = std::thread::spawn(move || {
            // A retired reader must not overwrite the slot of its successor.
            let publish = |mat| {
                hub.cameras[usize::from(channel)].publish_unless(mat, &flag);
            };
            match kind {
                SourceKind::Test(cfg) => synthetic::run(&cfg, channel, epoch, &flag, publish),
                SourceKind::Rtsp(cfg) => rtsp::run(&cfg, channel, &flag, publish),
            }
        });
        Reader {
            stop,
            thread,
            started: Instant::now(),
        }
    }
}

impl Drop for Sources {
    fn drop(&mut self) {
        self.set_active(Default::default());
        let deadline = Instant::now() + Duration::from_secs(5);
        for t in self.retired.drain(..) {
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
    }
}

/// Sleeps in small steps so a stop request is noticed quickly.
pub fn sleep_unless(stop: &AtomicBool, total: Duration) {
    let end = Instant::now() + total;
    while !stop.load(Ordering::Relaxed) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}
