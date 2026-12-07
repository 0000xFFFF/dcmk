//! OpenCV highgui window (needs X11 or Wayland).

use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use opencv::core::Mat;
use opencv::highgui;

use super::{Input, Output};
use crate::frame::lock;
use crate::geom::Pt;
use crate::keys::from_highgui;

const NAME: &str = "Motion";

pub struct Window {
    mouse: Arc<Mutex<Vec<Input>>>,
    size: (i32, i32),
    fullscreen: bool,
    /// Frames left in which the requested size is enforced.
    settling: u32,
}

impl Window {
    pub fn new(fullscreen: bool, width: i32, height: i32) -> Result<Window> {
        // Always resizable: AUTOSIZE windows can come up tiny on Wayland.
        let flags = highgui::WINDOW_NORMAL | highgui::WINDOW_GUI_NORMAL;
        highgui::named_window(NAME, flags)
            .context("cannot open a window (no display server? try --fb or --headless)")?;
        if fullscreen {
            highgui::set_window_property(
                NAME,
                highgui::WND_PROP_FULLSCREEN,
                f64::from(highgui::WINDOW_FULLSCREEN),
            )?;
        }
        if !fullscreen {
            highgui::resize_window(NAME, width, height)?;
        }
        let mouse = Arc::new(Mutex::new(Vec::new()));
        let events = mouse.clone();
        highgui::set_mouse_callback(
            NAME,
            Some(Box::new(move |event, x, y, _flags| {
                let p = Pt { x, y };
                if event == highgui::EVENT_MOUSEMOVE {
                    lock(&events).push(Input::Mouse(p));
                } else if event == highgui::EVENT_LBUTTONDOWN {
                    lock(&events).push(Input::Click(p));
                }
            })),
        )?;
        Ok(Window {
            mouse,
            size: (width, height),
            fullscreen,
            settling: 150,
        })
    }
}

impl Output for Window {
    fn present(&mut self, frame: &Mat) -> Result<()> {
        highgui::imshow(NAME, frame)?;
        // The window manager may apply the size late or ignore the first
        // request (seen on Wayland), so repeat it for the first moments.
        if self.settling > 0 {
            self.settling -= 1;
            if self.settling.is_multiple_of(10) {
                if self.fullscreen {
                    highgui::set_window_property(
                        NAME,
                        highgui::WND_PROP_FULLSCREEN,
                        f64::from(highgui::WINDOW_FULLSCREEN),
                    )?;
                } else {
                    highgui::resize_window(NAME, self.size.0, self.size.1)?;
                }
            }
        }
        Ok(())
    }

    fn poll(&mut self) -> Result<Vec<Input>> {
        // wait_key_ex also runs the window's event loop.
        let code = highgui::wait_key_ex(1)?;
        let mut inputs: Vec<Input> = lock(&self.mouse).drain(..).collect();
        inputs.extend(from_highgui(code).map(Input::Key));
        Ok(inputs)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = highgui::destroy_all_windows();
    }
}
