//! Where the picture goes: an OpenCV window, the Linux framebuffer, or nowhere.

pub mod cursor;
#[cfg(target_os = "linux")]
pub mod fb;
mod terminal;
pub mod window;

use anyhow::Result;
use opencv::core::Mat;

use crate::geom::Pt;
use crate::keys::Key;
pub use terminal::{Terminal, fix_newlines};

#[derive(Debug)]
pub enum Input {
    Key(Key),
    /// Mouse position in screen pixels.
    Mouse(Pt),
    Click(Pt),
    Quit,
}

pub trait Output {
    fn present(&mut self, frame: &Mat) -> Result<()>;
    /// Returns pending input without blocking for long.
    fn poll(&mut self) -> Result<Vec<Input>>;
}

/// No display at all (`--headless`), useful together with `--web`.
pub struct Headless(pub Terminal);

impl Output for Headless {
    fn present(&mut self, _: &Mat) -> Result<()> {
        Ok(())
    }
    fn poll(&mut self) -> Result<Vec<Input>> {
        self.0.poll()
    }
}
