//! Key bindings shared by the window and the terminal input.

use crate::app::{Action, Mode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Enter,
    Backspace,
}

pub fn action(key: Key) -> Option<Action> {
    Some(match key {
        Key::Char('q') => Action::Quit,
        Key::Char('m' | '*') => Action::ToggleMotion,
        Key::Char('l' | '/') => Action::ToggleZoomLargest,
        Key::Char('n') => Action::SetMode(Mode::Single),
        Key::Char('a') => Action::SetMode(Mode::All),
        Key::Char('s') => Action::SetMode(Mode::Sort),
        Key::Char('j') => Action::SetMode(Mode::Top),
        Key::Char('k') => Action::SetMode(Mode::King),
        Key::Up => Action::ModeUp,
        Key::Down => Action::ModeDown,
        Key::Char('i') | Key::PageUp => Action::ToggleInfo,
        Key::Char('o') | Key::PageDown => Action::ToggleMinimap,
        Key::Char('0') => Action::ToggleMinimapFull,
        Key::Char('f' | '+') => Action::ToggleFullscreen,
        Key::Char('t' | '.') => Action::ToggleTour,
        Key::Char('r') | Key::Backspace => Action::Reset,
        Key::Left => Action::NextChannel,
        Key::Right => Action::PrevChannel,
        Key::Char(c @ '1'..='8') => Action::Channel(c as u8 - b'0'),
        Key::Char('c') => Action::AddContourPoint,
        Key::Char('v') => Action::CloseContour,
        Key::Char('b') => Action::ClearContours,
        Key::Char('d') | Key::Enter => Action::ToggleAlarm,
        Key::Char('u') => Action::ToggleMulti,
        Key::Char('x') => Action::AddAlarmPixel,
        Key::Char('z') => Action::ClearAlarmPixels,
        _ => return None,
    })
}

/// Decodes `cv::waitKeyEx` codes (X11 keysyms on Linux, scan codes on Windows).
pub fn from_highgui(code: i32) -> Option<Key> {
    if code < 0 {
        return None;
    }
    match code {
        2_490_368 => return Some(Key::Up),
        2_621_440 => return Some(Key::Down),
        2_424_832 => return Some(Key::Left),
        2_555_904 => return Some(Key::Right),
        2_162_688 => return Some(Key::PageUp),
        2_228_224 => return Some(Key::PageDown),
        _ => {}
    }
    // Some backends put modifier state above the low 16 bits.
    Some(match code & 0xffff {
        0xff52 => Key::Up,
        0xff54 => Key::Down,
        0xff51 => Key::Left,
        0xff53 => Key::Right,
        0xff55 => Key::PageUp,
        0xff56 => Key::PageDown,
        13 | 10 | 0xff0d | 0xff8d => Key::Enter,
        8 | 0xff08 => Key::Backspace,
        // Keypad.
        0xffaa => Key::Char('*'),
        0xffab => Key::Char('+'),
        0xffae => Key::Char('.'),
        0xffaf => Key::Char('/'),
        n @ 0xffb0..=0xffb9 => Key::Char(char::from(b'0' + (n - 0xffb0) as u8)),
        c @ 0x20..=0x7e => Key::Char(c as u8 as char),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_window_key_codes() {
        assert_eq!(from_highgui(-1), None);
        assert_eq!(from_highgui(i32::from(b'q')), Some(Key::Char('q')));
        assert_eq!(from_highgui(0xff51), Some(Key::Left));
        assert_eq!(from_highgui(0x10ff53), Some(Key::Right));
        // Capital letters must not be mistaken for arrows.
        assert_eq!(from_highgui(i32::from(b'Q')), Some(Key::Char('Q')));
        assert_eq!(action(Key::Char('Q')), None);
        assert_eq!(action(Key::Char('8')), Some(Action::Channel(8)));
        assert_eq!(action(Key::Char('9')), None);
    }
}
