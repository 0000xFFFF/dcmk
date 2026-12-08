//! Command line. Long names match the C++ version, and its multi letter short
//! flags (`-ww`, `-fs`, `-dm`, ...) are still accepted.

use std::net::SocketAddr;

use clap::{ArgAction, Parser, ValueEnum};

const ALIASES: &[(&str, &str)] = &[
    ("-ww", "--width"),
    ("-wh", "--height"),
    ("-fs", "--fullscreen"),
    ("-st", "--subtype"),
    ("-dm", "--display_mode"),
    ("-ch", "--current_channel"),
    ("-efc", "--enable_fullscreen_channel"),
    ("-em", "--enable_motion"),
    ("-ra", "--rarea"),
    ("-ms", "--motion_detect_min_ms"),
    ("-emzl", "--enable_motion_zoom_largest"),
    ("-smd", "--sleep_ms_draw"),
    ("-smm", "--sleep_ms_motion"),
    ("-et", "--enable_tour"),
    ("-tms", "--tour_ms"),
    ("-ei", "--enable_info"),
    ("-eil", "--enable_info_line"),
    ("-eir", "--enable_info_rect"),
    ("-emm", "--enable_minimap"),
    ("-emf", "--enable_minimap_fullscreen"),
    ("-iamake", "--ignore_alarm_make"),
    ("-eic", "--enable_ignore_contours"),
    ("-ic", "--ignore_contours"),
    ("-icf", "--ignore_contours_file"),
    ("-eap", "--enable_alarm_pixels"),
    ("-ap", "--alarm_pixels"),
    ("-apf", "--alarm_pixels_file"),
    ("-fc", "--focus_channel"),
    ("-fca", "--focus_channel_area"),
    ("-fcs", "--focus_channel_sound"),
    ("-v", "--version"),
    ("-lc", "--low_cpu"),
    ("-lchqm", "--low_cpu_hq_motion"),
    ("-lchqmd", "--low_cpu_hq_motion_dual"),
];

pub fn expand_aliases(args: impl IntoIterator<Item = String>) -> Vec<String> {
    args.into_iter()
        .map(|a| {
            let (name, value) = match a.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (a.as_str(), None),
            };
            match ALIASES.iter().find(|(short, _)| *short == name) {
                Some((_, long)) => match value {
                    Some(v) => format!("{long}={v}"),
                    None => long.to_string(),
                },
                None => a,
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum HwAccel {
    Auto,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum TestMotion {
    /// One camera moves at a time, followed by a quiet pause.
    Turns,
    /// Every camera moves all the time.
    All,
}

/// A 0/1 option, as in the C++ version.
fn parse_fps(s: &str) -> Result<f64, String> {
    let fps: f64 = s.parse().map_err(|_| format!("`{s}` is not a number"))?;
    if (0.1..=240.0).contains(&fps) {
        Ok(fps)
    } else {
        Err("fps must be between 0.1 and 240".into())
    }
}

fn parse_fps_cam(s: &str) -> Result<(u8, f64), String> {
    let (index, fps) = s
        .split_once('=')
        .ok_or("expected INDEX=FPS, for example 3=10")?;
    let index: u8 = index
        .trim()
        .parse()
        .ok()
        .filter(|i| *i <= crate::geom::CHANNELS)
        .ok_or_else(|| format!("camera index must be 0-{}", crate::geom::CHANNELS))?;
    Ok((index, parse_fps(fps.trim())?))
}

macro_rules! switch {
    () => {
        clap::value_parser!(u8).range(0..=1)
    };
}

#[derive(Parser, Debug)]
#[command(
    name = "dcmk",
    version,
    about = "motion detection kiosk for dahua cameras"
)]
pub struct Cli {
    /// Camera recorder address
    #[arg(short, long, required_unless_present_any = ["test", "url"], help_heading = "Connection")]
    pub ip: Option<String>,
    /// Account username
    #[arg(short, long, required_unless_present_any = ["test", "url"], help_heading = "Connection")]
    pub username: Option<String>,
    /// Account password (the environment variable keeps it out of `ps`)
    #[arg(short, long, env = "DCMK_PASSWORD", hide_env_values = true,
          required_unless_present_any = ["test", "url"], help_heading = "Connection")]
    pub password: Option<String>,
    /// Custom stream URL with {channel} and {subtype} placeholders
    #[arg(long, help_heading = "Connection")]
    pub url: Option<String>,
    /// Camera stream: 0 = full quality, 1 = smaller
    #[arg(long = "subtype", default_value_t = 0, value_parser = switch!(), help_heading = "Connection")]
    pub subtype: u8,
    /// Video decoding on the GPU
    #[arg(long, value_enum, default_value_t = HwAccel::Auto, help_heading = "Connection")]
    pub hwaccel: HwAccel,

    /// Run without cameras: animated test feeds
    #[arg(long, help_heading = "Test mode")]
    pub test: bool,
    /// Width of each simulated camera
    #[arg(long = "test-width", default_value_t = 1920, requires = "test",
          value_parser = clap::value_parser!(i32).range(64..=7680), help_heading = "Test mode")]
    pub test_width: i32,
    /// Height of each simulated camera
    #[arg(long = "test-height", default_value_t = 1080, requires = "test",
          value_parser = clap::value_parser!(i32).range(64..=4320), help_heading = "Test mode")]
    pub test_height: i32,
    /// How the test cameras move
    #[arg(long = "test-motion", value_enum, default_value_t = TestMotion::Turns,
          requires = "test", help_heading = "Test mode")]
    pub test_motion: TestMotion,

    /// Window width
    #[arg(long, default_value_t = 1536, value_parser = clap::value_parser!(i32).range(64..=15360), help_heading = "Display")]
    pub width: i32,
    /// Window height
    #[arg(long, default_value_t = 864, value_parser = clap::value_parser!(i32).range(64..=8640), help_heading = "Display")]
    pub height: i32,
    /// Start the window in fullscreen
    #[arg(long, action = ArgAction::SetTrue, help_heading = "Display")]
    pub fullscreen: bool,
    /// Hide the mouse pointer (invisible cursor theme)
    #[arg(long, action = ArgAction::SetTrue, help_heading = "Display")]
    pub hide_cursor: bool,
    /// Detect the window size with xrandr
    #[arg(short, long, help_heading = "Display")]
    pub detect: bool,
    /// Which xrandr resolution to use with --detect
    #[arg(short, long, default_value_t = 0, help_heading = "Display")]
    pub resolution: usize,
    /// Draw straight to the framebuffer, filling the whole screen
    #[arg(long, num_args = 0..=1, default_missing_value = "/dev/fb0", value_name = "DEVICE",
          conflicts_with_all = ["headless", "detect", "width", "height", "ignore_alarm_make"],
          help_heading = "Display")]
    pub fb: Option<String>,
    /// No local display (combine with --web)
    #[arg(long, conflicts_with = "ignore_alarm_make", help_heading = "Display")]
    pub headless: bool,

    /// Serve live video to browsers (off unless this option is given)
    #[arg(long, num_args = 0..=1, default_missing_value = "127.0.0.1:8080",
          value_name = "ADDR:PORT", help_heading = "Web")]
    pub web: Option<SocketAddr>,
    /// Password for the web stream, required when not on localhost
    #[arg(
        long = "web-token",
        env = "DCMK_WEB_TOKEN",
        hide_env_values = true,
        help_heading = "Web"
    )]
    pub web_token: Option<String>,
    /// Frames per second sent to browsers
    #[arg(long = "web-fps", default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..=30), help_heading = "Web")]
    pub web_fps: u32,

    /// 0 = single, 1 = all, 2 = sort, 3 = king, 4 = top
    #[arg(long = "display_mode", default_value_t = 3, value_parser = clap::value_parser!(i32).range(0..=4), help_heading = "Start")]
    pub display_mode: i32,
    /// Channel to start with
    #[arg(long = "current_channel", default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=8), help_heading = "Start")]
    pub current_channel: u8,
    #[arg(long = "enable_fullscreen_channel", default_value_t = 0, value_parser = switch!(), help_heading = "Start")]
    pub enable_fullscreen_channel: u8,

    #[arg(long = "enable_motion", default_value_t = 1, value_parser = switch!(), help_heading = "Motion")]
    pub enable_motion: u8,
    /// Minimum contour area
    #[arg(short, long, default_value_t = 10, help_heading = "Motion")]
    pub area: i32,
    /// Minimum bounding rectangle area
    #[arg(long, default_value_t = 0, help_heading = "Motion")]
    pub rarea: i32,
    /// Milliseconds of motion before switching channel
    #[arg(
        long = "motion_detect_min_ms",
        default_value_t = 1000,
        help_heading = "Motion"
    )]
    pub motion_detect_min_ms: u64,
    /// With several cameras moving, show all of them (most motion largest)
    #[arg(long = "multi-motion", help_heading = "Motion")]
    pub multi_motion: bool,
    #[arg(long = "enable_motion_zoom_largest", default_value_t = 1, value_parser = switch!(), help_heading = "Motion")]
    pub enable_motion_zoom_largest: u8,

    /// Frame rate limit for every camera (test cameras run at this rate,
    /// real streams are thinned out to it; default: as sent / 25 in --test)
    #[arg(long, value_parser = parse_fps, help_heading = "Timing")]
    pub fps: Option<f64>,
    /// Frame rate for one camera only, as INDEX=FPS (0 = mosaic, 1-8 = cameras).
    /// Repeatable; wins over --fps. Example: --fps-cam 3=5 --fps-cam 4=30
    #[arg(long = "fps-cam", value_name = "INDEX=FPS", value_parser = parse_fps_cam, help_heading = "Timing")]
    pub fps_cam: Vec<(u8, f64)>,
    /// Show the "stream frozen" warning after this many ms without a new
    /// frame (0 = never). Keep it above 1000 / fps.
    #[arg(long = "frozen-ms", default_value_t = 2000, help_heading = "Timing")]
    pub frozen_ms: u64,
    /// Draw loop period in ms (-1 = follow the camera frame rate)
    #[arg(long = "sleep_ms_draw", default_value_t = -1, allow_negative_numbers = true, help_heading = "Timing")]
    pub sleep_ms_draw: i64,
    /// Extra pause after each detection in ms (-1 = once per new frame)
    #[arg(long = "sleep_ms_motion", default_value_t = -1, allow_negative_numbers = true, help_heading = "Timing")]
    pub sleep_ms_motion: i64,

    /// Switch channels every --tour_ms
    #[arg(long = "enable_tour", default_value_t = 0, value_parser = switch!(), help_heading = "Tour")]
    pub enable_tour: u8,
    #[arg(long = "tour_ms", default_value_t = 3000, value_parser = clap::value_parser!(u64).range(100..), help_heading = "Tour")]
    pub tour_ms: u64,

    #[arg(long = "enable_info", default_value_t = 0, value_parser = switch!(), help_heading = "Info")]
    pub enable_info: u8,
    #[arg(long = "enable_info_line", default_value_t = 1, value_parser = switch!(), help_heading = "Info")]
    pub enable_info_line: u8,
    #[arg(long = "enable_info_rect", default_value_t = 1, value_parser = switch!(), help_heading = "Info")]
    pub enable_info_rect: u8,
    #[arg(long = "enable_minimap", default_value_t = 0, value_parser = switch!(), help_heading = "Info")]
    pub enable_minimap: u8,
    #[arg(long = "enable_minimap_fullscreen", default_value_t = 0, value_parser = switch!(), help_heading = "Info")]
    pub enable_minimap_fullscreen: u8,

    /// Create ignore areas (c, v, b) and alarm pixels (x, z) with the mouse
    #[arg(long = "ignore_alarm_make", help_heading = "Ignore & alarm")]
    pub ignore_alarm_make: bool,
    #[arg(long = "enable_ignore_contours", default_value_t = 1, value_parser = switch!(), help_heading = "Ignore & alarm")]
    pub enable_ignore_contours: u8,
    /// "<x>x<y> ...,<x>x<y> ..."
    #[arg(long = "ignore_contours", help_heading = "Ignore & alarm")]
    pub ignore_contours: Option<String>,
    /// File with one contour per line
    #[arg(long = "ignore_contours_file", help_heading = "Ignore & alarm")]
    pub ignore_contours_file: Option<String>,
    #[arg(long = "enable_alarm_pixels", default_value_t = 1, value_parser = switch!(), help_heading = "Ignore & alarm")]
    pub enable_alarm_pixels: u8,
    /// "<x>x<y> <x>x<y> ..."
    #[arg(long = "alarm_pixels", help_heading = "Ignore & alarm")]
    pub alarm_pixels: Option<String>,
    /// File with alarm pixels
    #[arg(long = "alarm_pixels_file", help_heading = "Ignore & alarm")]
    pub alarm_pixels_file: Option<String>,

    /// Load only this camera and detect motion on it
    #[arg(long = "focus_channel", value_parser = clap::value_parser!(u8).range(1..=8), help_heading = "Focus")]
    pub focus_channel: Option<u8>,
    /// "<x>x<y> <w>x<h>" part of the focused camera to use
    #[arg(
        long = "focus_channel_area",
        requires = "focus_channel",
        help_heading = "Focus"
    )]
    pub focus_channel_area: Option<String>,
    #[arg(long = "focus_channel_sound", default_value_t = 0, value_parser = switch!(), help_heading = "Focus")]
    pub focus_channel_sound: u8,

    /// Only load channel 0 and crop the cameras out of it
    #[arg(long = "low_cpu", default_value_t = 0, value_parser = switch!(), help_heading = "Low CPU")]
    pub low_cpu: u8,
    /// Low CPU mode, but load the selected camera in high quality
    #[arg(long = "low_cpu_hq_motion", default_value_t = 0, value_parser = switch!(), help_heading = "Low CPU")]
    pub low_cpu_hq_motion: u8,
    /// Also keep the previous camera loaded
    #[arg(long = "low_cpu_hq_motion_dual", default_value_t = 0, value_parser = switch!(), help_heading = "Low CPU")]
    pub low_cpu_hq_motion_dual: u8,
}

impl Cli {
    /// The high quality options only make sense in low CPU mode, so they enable it.
    pub fn low_cpu_mode(&self) -> bool {
        self.low_cpu == 1 || self.low_cpu_hq_motion == 1 || self.low_cpu_hq_motion_dual == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(expand_aliases(
            std::iter::once("dcmk")
                .chain(line.split_whitespace())
                .map(str::to_string),
        ))
    }

    #[test]
    fn fps_and_frozen_options() {
        let c = parse("--test --fps 15 --fps-cam 3=5 --fps-cam 4=30 --frozen-ms 500").unwrap();
        assert_eq!(c.fps, Some(15.0));
        assert_eq!(c.fps_cam, vec![(3, 5.0), (4, 30.0)]);
        assert_eq!(c.frozen_ms, 500);
        let d = parse("--test").unwrap();
        assert_eq!((d.fps, d.frozen_ms), (None, 2000));
        for bad in [
            "--fps 0",
            "--fps abc",
            "--fps-cam 3",
            "--fps-cam 9=10",
            "--fps-cam 1=0",
        ] {
            assert!(parse(bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn definition_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn test_mode_needs_no_credentials() {
        let c = parse("--test").unwrap();
        assert_eq!((c.test_width, c.test_height), (1920, 1080));
        assert!(parse("").is_err());
        assert!(parse("--test-width 800 -i a -u b -p c").is_err());
    }

    #[test]
    fn old_flags_still_work() {
        let c = parse("-i h -u u -p p -ww 800 -wh=600 -fs -dm 1 -ch 3 -em 0 -a 5 -fc 2 -d -r 1")
            .unwrap();
        assert_eq!(
            (c.width, c.height, c.display_mode, c.current_channel),
            (800, 600, 1, 3)
        );
        assert!(c.fullscreen && c.detect);
        assert_eq!(
            (c.enable_motion, c.area, c.focus_channel, c.resolution),
            (0, 5, Some(2), 1)
        );
    }

    #[test]
    fn framebuffer_and_web_defaults() {
        let c = parse("--test --fb --web").unwrap();
        assert_eq!(c.fb.as_deref(), Some("/dev/fb0"));
        assert_eq!(c.web.unwrap().to_string(), "127.0.0.1:8080");
        assert!(parse("--test --fb --headless").is_err());
        assert!(parse("--test --current_channel 9").is_err());
    }
}
