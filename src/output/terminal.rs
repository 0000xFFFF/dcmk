//! Keyboard input from the controlling terminal, used when there is no window.

use std::io::IsTerminal;
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal;

use super::Input;
use crate::keys::Key;

pub struct Terminal {
    raw: bool,
}

impl Terminal {
    pub fn new() -> Result<Terminal> {
        let raw = std::io::stdin().is_terminal();
        if raw {
            terminal::enable_raw_mode()?;
        }
        Ok(Terminal { raw })
    }

    pub fn poll(&mut self) -> Result<Vec<Input>> {
        let mut inputs = Vec::new();
        if !self.raw {
            return Ok(inputs);
        }
        // crossterm spins forever on a closed terminal, so check for that first.
        if hung_up() {
            self.raw = false;
            let _ = terminal::disable_raw_mode();
            inputs.push(Input::Quit);
            return Ok(inputs);
        }
        while event::poll(Duration::ZERO)? {
            let Event::Key(k) = event::read()? else {
                continue;
            };
            if k.kind == KeyEventKind::Release {
                continue;
            }
            // Raw mode swallows Ctrl-C, so handle it here.
            if k.modifiers.contains(KeyModifiers::CONTROL) {
                if matches!(k.code, KeyCode::Char('c')) {
                    inputs.push(Input::Quit);
                }
                continue;
            }
            let key = match k.code {
                KeyCode::Char(c) => Key::Char(c),
                KeyCode::Up => Key::Up,
                KeyCode::Down => Key::Down,
                KeyCode::Left => Key::Left,
                KeyCode::Right => Key::Right,
                KeyCode::PageUp => Key::PageUp,
                KeyCode::PageDown => Key::PageDown,
                KeyCode::Enter => Key::Enter,
                KeyCode::Backspace => Key::Backspace,
                _ => continue,
            };
            inputs.push(Input::Key(key));
        }
        Ok(inputs)
    }
}

#[cfg(not(unix))]
fn hung_up() -> bool {
    false
}

#[cfg(unix)]
fn hung_up() -> bool {
    let mut fd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd, no waiting.
    let ready = unsafe { libc::poll(&mut fd, 1, 0) };
    ready > 0 && fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if self.raw {
            let _ = terminal::disable_raw_mode();
        }
    }
}

/// `println!` that also returns the cursor to column 0 while in raw mode.
/// (Windows consoles already do this.)
#[cfg(not(unix))]
pub fn fix_newlines() {}

/// `println!` that also returns the cursor to column 0 while in raw mode.
#[cfg(unix)]
pub fn fix_newlines() {
    if terminal::is_raw_mode_enabled().unwrap_or(false) {
        // Keep output processing on so log lines stay aligned.
        // SAFETY: tcgetattr/tcsetattr on stdin with a properly sized struct.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut t) == 0 {
                t.c_oflag |= libc::OPOST | libc::ONLCR;
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &t);
            }
        }
    }
}
