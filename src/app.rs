//! All runtime state and the rules that change it. No I/O and no OpenCV, so it
//! can be tested directly.

use std::time::{Duration, Instant};

use crate::geom::{Area, CHANNELS, Pt, channel_at, format_contours, format_points};

pub const LINGER: Duration = Duration::from_millis(3000);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Single = 0,
    All = 1,
    Sort = 2,
    King = 3,
    Top = 4,
}

impl Mode {
    pub fn from_index(i: i32) -> Mode {
        match i.clamp(0, 4) {
            0 => Mode::Single,
            1 => Mode::All,
            2 => Mode::Sort,
            3 => Mode::King,
            _ => Mode::Top,
        }
    }
}

/// What the screen should show right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The motion detector's own frame, full screen.
    Detection,
    Channel(u8),
    Grid(Mode),
    /// Every camera that currently sees motion, biggest first.
    Multi,
}

/// The user-toggleable switches; `reset` restores the startup values.
#[derive(Clone, Copy, Debug)]
pub struct Toggles {
    pub motion: bool,
    pub zoom_largest: bool,
    pub tour: bool,
    pub info: bool,
    pub info_line: bool,
    pub info_rect: bool,
    pub minimap: bool,
    pub minimap_full: bool,
    pub fullscreen: bool,
    pub ignore: bool,
    pub alarm: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MotionState {
    pub detected: bool,
    /// Motion has lasted at least the configured minimum.
    pub sustained: bool,
    pub linger_since: Option<Instant>,
    pub region: Option<Area>,
    started: Option<Instant>,
    /// Per camera: moving area in mosaic pixels, since when, and last time it counted.
    channel_area: [i64; CHANNELS as usize],
    channel_started: [Option<Instant>; CHANNELS as usize],
    channel_seen: [Option<Instant>; CHANNELS as usize],
}

impl MotionState {
    pub fn lingering(&self) -> bool {
        self.linger_since.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Quit,
    ToggleMotion,
    ToggleZoomLargest,
    SetMode(Mode),
    ModeUp,
    ModeDown,
    ToggleInfo,
    ToggleMinimap,
    ToggleMinimapFull,
    ToggleFullscreen,
    ToggleTour,
    ToggleAlarm,
    Reset,
    NextChannel,
    PrevChannel,
    Channel(u8),
    AddContourPoint,
    CloseContour,
    ClearContours,
    AddAlarmPixel,
    ClearAlarmPixels,
    ToggleMulti,
}

#[derive(Clone, Debug)]
pub struct App {
    pub toggles: Toggles,
    startup: Toggles,
    pub mode: Mode,
    pub current: u8,
    pub previous: Option<u8>,
    /// Channels ordered by how recently they were selected.
    pub order: [u8; CHANNELS as usize],
    pub focus: Option<u8>,
    pub motion: MotionState,
    pub motion_min: Duration,
    pub tour_interval: Duration,
    pub tour_since: Option<Instant>,
    tour_channel: u8,
    pub ignore: Vec<Vec<Pt>>,
    pub ignore_draft: Vec<Pt>,
    pub alarm: Vec<Pt>,
    /// Mouse position in detection frame coordinates.
    pub mouse: Option<Pt>,
    pub quit: bool,
    /// Show every camera with motion at once instead of only the biggest.
    pub multi_motion: bool,
}

impl App {
    pub fn new(
        toggles: Toggles,
        mode: Mode,
        channel: u8,
        focus: Option<u8>,
        motion_min: Duration,
        tour_interval: Duration,
    ) -> App {
        let mut app = App {
            toggles,
            startup: toggles,
            mode,
            current: 1,
            previous: None,
            order: [1, 2, 3, 4, 5, 6, 7, 8],
            focus,
            motion: MotionState::default(),
            motion_min,
            tour_interval,
            tour_since: None,
            tour_channel: 1,
            ignore: Vec::new(),
            ignore_draft: Vec::new(),
            alarm: Vec::new(),
            mouse: None,
            quit: false,
            multi_motion: false,
        };
        app.change_channel(focus.unwrap_or(channel));
        app.previous = None;
        app
    }

    pub fn change_channel(&mut self, ch: u8) {
        if !(1..=CHANNELS).contains(&ch) || ch == self.current {
            return;
        }
        self.previous = Some(self.current);
        self.current = ch;
        if let Some(i) = self.order.iter().position(|&c| c == ch) {
            self.order[..=i].rotate_right(1);
        }
    }

    pub fn view(&self) -> View {
        let t = &self.toggles;
        if t.minimap_full || self.focus.is_some() {
            View::Detection
        } else if t.fullscreen || self.mode == Mode::Single {
            View::Channel(self.current)
        } else if t.motion && t.zoom_largest && (self.motion.sustained || self.motion.lingering()) {
            if self.multi_channels().len() >= 2 {
                View::Multi
            } else {
                View::Channel(self.current)
            }
        } else {
            View::Grid(self.mode)
        }
    }

    /// Cameras showing motion, the one with the most moving area first.
    /// Empty unless multi motion is on.
    pub fn multi_channels(&self) -> Vec<u8> {
        if !self.multi_motion || !self.toggles.motion {
            return Vec::new();
        }
        let m = &self.motion;
        let mut list: Vec<u8> = (1..=CHANNELS)
            .filter(|&c| m.channel_seen[usize::from(c - 1)].is_some())
            .collect();
        list.sort_by_key(|&c| (std::cmp::Reverse(m.channel_area[usize::from(c - 1)]), c));
        list
    }

    /// Feeds all moving regions of one detector run into the state.
    pub fn on_regions(&mut self, now: Instant, regions: &[Area]) {
        if self.toggles.motion {
            let mut area = [0i64; CHANNELS as usize];
            for r in regions {
                let ch = channel_at(r.x + r.w / 2, r.y + r.h / 2);
                area[usize::from(ch - 1)] += i64::from(r.w) * i64::from(r.h);
            }
            let min = self.motion_min;
            let m = &mut self.motion;
            #[allow(clippy::needless_range_loop)] // five parallel arrays
            for i in 0..CHANNELS as usize {
                if area[i] > 0 {
                    m.channel_area[i] = area[i];
                    let start = *m.channel_started[i].get_or_insert(now);
                    if now.duration_since(start) >= min {
                        m.channel_seen[i] = Some(now);
                    }
                } else {
                    m.channel_started[i] = None;
                }
                if m.channel_seen[i].is_some_and(|t| now.duration_since(t) >= LINGER) {
                    m.channel_seen[i] = None;
                    m.channel_area[i] = 0;
                }
            }
        }
        let largest = regions
            .iter()
            .copied()
            .max_by_key(|r| i64::from(r.w) * i64::from(r.h));
        self.on_motion(now, largest);
    }

    pub fn tick(&mut self, now: Instant) {
        if !self.toggles.tour {
            self.tour_since = None;
            return;
        }
        let since = *self.tour_since.get_or_insert(now);
        if now.duration_since(since) >= self.tour_interval {
            self.tour_since = Some(now);
            self.tour_channel = self.tour_channel % CHANNELS + 1;
            self.change_channel(self.tour_channel);
        }
    }

    /// Feeds one detector result (largest moving region, if any) into the state.
    pub fn on_motion(&mut self, now: Instant, region: Option<Area>) {
        if !self.toggles.motion {
            return;
        }
        let m = &mut self.motion;
        m.detected = region.is_some();
        match region {
            Some(r) => {
                m.region = Some(r);
                let started = *m.started.get_or_insert(now);
                m.sustained = now.duration_since(started) >= self.motion_min;
                if m.sustained {
                    m.linger_since = Some(now);
                }
            }
            None => {
                m.started = None;
                m.sustained = false;
            }
        }
        if m.linger_since
            .is_some_and(|t| now.duration_since(t) >= LINGER)
        {
            m.linger_since = None;
        }
        if self.motion.sustained
            && self.focus.is_none()
            && let Some(r) = region
        {
            self.change_channel(channel_at(r.x + r.w / 2, r.y + r.h / 2));
        }
    }

    pub fn apply(&mut self, action: Action) {
        let t = &mut self.toggles;
        match action {
            Action::Quit => self.quit = true,
            Action::ToggleMotion => {
                t.motion = !t.motion;
                if !t.motion {
                    self.motion = MotionState::default();
                }
            }
            Action::ToggleZoomLargest => t.zoom_largest = !t.zoom_largest,
            Action::SetMode(m) => self.mode = m,
            Action::ModeUp => self.mode = Mode::from_index(self.mode as i32 + 1),
            Action::ModeDown => self.mode = Mode::from_index(self.mode as i32 - 1),
            Action::ToggleInfo => t.info = !t.info,
            Action::ToggleMinimap => t.minimap = !t.minimap,
            Action::ToggleMinimapFull => t.minimap_full = !t.minimap_full,
            Action::ToggleFullscreen => t.fullscreen = !t.fullscreen,
            Action::ToggleTour => t.tour = !t.tour,
            Action::ToggleAlarm => t.alarm = !t.alarm,
            Action::ToggleMulti => self.multi_motion = !self.multi_motion,
            Action::Reset => {
                self.toggles = self.startup;
                self.motion = MotionState::default();
                self.change_channel(self.focus.unwrap_or(1));
                self.order = [1, 2, 3, 4, 5, 6, 7, 8];
                if let Some(i) = self.order.iter().position(|&c| c == self.current) {
                    self.order[..=i].rotate_right(1);
                }
            }
            Action::NextChannel => self.change_channel(self.current % CHANNELS + 1),
            Action::PrevChannel => {
                self.change_channel((self.current + CHANNELS - 2) % CHANNELS + 1)
            }
            Action::Channel(c) => self.change_channel(c),
            Action::AddContourPoint => {
                if let Some(p) = self.mouse {
                    println!("point: {}x{}", p.x, p.y);
                    self.ignore_draft.push(p);
                }
            }
            Action::CloseContour => {
                if !self.ignore_draft.is_empty() {
                    println!("contour: {}", format_points(&self.ignore_draft));
                    self.ignore.push(std::mem::take(&mut self.ignore_draft));
                    println!("-ic \"{}\"", format_contours(&self.ignore));
                }
            }
            Action::ClearContours => {
                self.ignore.clear();
                self.ignore_draft.clear();
                println!("cleared all ignore contours");
            }
            Action::AddAlarmPixel => {
                if let Some(p) = self.mouse {
                    self.alarm.push(p);
                    println!("-ap \"{}\"", format_points(&self.alarm));
                }
            }
            Action::ClearAlarmPixels => {
                self.alarm.clear();
                println!("cleared all alarm pixels");
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::geom::cell_area;

    pub(crate) fn app() -> App {
        let toggles = Toggles {
            motion: true,
            zoom_largest: true,
            tour: false,
            info: false,
            info_line: true,
            info_rect: true,
            minimap: false,
            minimap_full: false,
            fullscreen: false,
            ignore: true,
            alarm: true,
        };
        App::new(
            toggles,
            Mode::King,
            1,
            None,
            Duration::from_secs(1),
            Duration::from_secs(3),
        )
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn selecting_moves_channel_to_front() {
        let mut a = app();
        a.apply(Action::Channel(5));
        assert_eq!(a.order, [5, 1, 2, 3, 4, 6, 7, 8]);
        a.apply(Action::Channel(3));
        assert_eq!(a.order, [3, 5, 1, 2, 4, 6, 7, 8]);
        assert_eq!(a.previous, Some(5));
        a.apply(Action::Channel(9));
        assert_eq!(a.current, 3);
    }

    #[test]
    fn next_and_previous_wrap() {
        let mut a = app();
        a.apply(Action::PrevChannel);
        assert_eq!(a.current, 8);
        a.apply(Action::NextChannel);
        assert_eq!(a.current, 1);
    }

    #[test]
    fn motion_must_be_sustained_then_lingers() {
        let mut a = app();
        let t = Instant::now();
        let c = cell_area(6);
        let r = Some(Area::new(c.x + 50, c.y + 50, 20, 20));
        a.on_motion(t, r);
        assert_eq!((a.current, a.view()), (1, View::Grid(Mode::King)));
        a.on_motion(t + ms(1000), r);
        assert_eq!((a.current, a.view()), (6, View::Channel(6)));
        a.on_motion(t + ms(1100), None);
        assert!(!a.motion.sustained);
        assert_eq!(a.view(), View::Channel(6));
        a.on_motion(t + ms(4100), None);
        assert_eq!(a.view(), View::Grid(Mode::King));
    }

    #[test]
    fn disabling_motion_clears_it_and_ignores_late_results() {
        let mut a = app();
        let t = Instant::now();
        let r = Some(Area::new(300, 300, 10, 10));
        a.on_motion(t, r);
        a.on_motion(t + ms(2000), r);
        a.apply(Action::ToggleMotion);
        a.on_motion(t + ms(2100), r);
        assert!(!a.motion.detected && !a.motion.lingering());
    }

    #[test]
    fn several_cameras_with_motion_are_ranked_by_area() {
        let mut a = app();
        a.multi_motion = true;
        let t = Instant::now();
        let r = |ch: u8, size: i32| {
            let c = cell_area(ch);
            Area::new(c.x + 10, c.y + 10, size, size)
        };
        let regions = [r(2, 20), r(5, 60), r(7, 40), r(5, 10)];
        a.on_regions(t, &regions);
        assert!(a.multi_channels().is_empty());
        a.on_regions(t + ms(1000), &regions);
        assert_eq!(a.multi_channels(), [5, 7, 2]);
        assert_eq!(a.view(), View::Multi);
        // Only one left: back to a single camera.
        a.on_regions(t + ms(1100), &[r(5, 60)]);
        a.on_regions(t + ms(4200), &[r(5, 60)]);
        assert_eq!(a.multi_channels(), [5]);
        assert_eq!(a.view(), View::Channel(5));
        a.on_regions(t + ms(9000), &[]);
        assert!(a.multi_channels().is_empty());
        a.multi_motion = false;
        a.on_regions(t + ms(9100), &[r(1, 50), r(3, 50)]);
        a.on_regions(t + ms(10200), &[r(1, 50), r(3, 50)]);
        assert!(!matches!(a.view(), View::Multi));
    }

    #[test]
    fn tour_cycles_channels() {
        let mut a = app();
        a.apply(Action::ToggleTour);
        let t = Instant::now();
        a.tick(t);
        a.tick(t + ms(2999));
        assert_eq!(a.current, 1);
        a.tick(t + ms(3000));
        assert_eq!(a.current, 2);
    }

    #[test]
    fn drawing_contours_and_alarm_pixels() {
        let mut a = app();
        a.apply(Action::AddContourPoint);
        assert!(a.ignore_draft.is_empty());
        a.mouse = Some(Pt { x: 1, y: 2 });
        a.apply(Action::AddContourPoint);
        a.apply(Action::CloseContour);
        a.apply(Action::AddAlarmPixel);
        assert_eq!((a.ignore.len(), a.alarm.len()), (1, 1));
        a.apply(Action::ClearContours);
        a.apply(Action::ClearAlarmPixels);
        assert!(a.ignore.is_empty() && a.alarm.is_empty());
    }

    #[test]
    fn reset_restores_startup_state() {
        let mut a = app();
        a.apply(Action::Channel(4));
        a.apply(Action::ToggleInfo);
        a.apply(Action::Reset);
        assert_eq!(a.current, 1);
        assert_eq!(a.order, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(!a.toggles.info);
    }
}
