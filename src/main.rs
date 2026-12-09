mod app;
mod cli;
mod detect;
mod frame;
mod geom;
mod keys;
mod motion;
mod output;
mod render;
mod sound;
mod source;
mod web;

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Parser;

use app::{Action, App, Mode, Toggles, View};
use cli::{Cli, HwAccel, TestMotion};
use frame::{Hub, lock};
use geom::{MOSAIC_H, MOSAIC_W, Pt};
use output::window::Window;
use output::{Headless, Input, Output, Terminal};
use render::Renderer;
use source::{RtspConfig, SourceKind, Sources, TestConfig};

fn main() -> Result<()> {
    let cli = Cli::parse_from(cli::expand_aliases(std::env::args()));
    if cli.hide_cursor {
        // Has to happen before threads and the window toolkit start.
        output::cursor::hide()?;
    }
    run(cli)
}

fn initial_state(cli: &Cli) -> Result<App> {
    let make = cli.ignore_alarm_make;
    let toggles = Toggles {
        motion: cli.enable_motion == 1,
        zoom_largest: cli.enable_motion_zoom_largest == 1,
        tour: cli.enable_tour == 1,
        info: cli.enable_info == 1,
        info_line: cli.enable_info_line == 1,
        info_rect: cli.enable_info_rect == 1,
        minimap: cli.enable_minimap == 1,
        minimap_full: make || cli.enable_minimap_fullscreen == 1,
        fullscreen: cli.enable_fullscreen_channel == 1,
        ignore: make || cli.enable_ignore_contours == 1,
        alarm: make || cli.enable_alarm_pixels == 1,
    };
    let mut app = App::new(
        toggles,
        Mode::from_index(cli.display_mode),
        cli.current_channel,
        cli.focus_channel,
        Duration::from_millis(cli.motion_detect_min_ms),
        Duration::from_millis(cli.tour_ms),
    );
    app.multi_motion = cli.multi_motion;
    let read = |path: &String| {
        std::fs::read_to_string(path).with_context(|| format!("cannot read {path}"))
    };
    if let Some(text) = &cli.ignore_contours {
        app.ignore.extend(geom::parse_contours(text)?);
    }
    if let Some(path) = &cli.ignore_contours_file {
        app.ignore.extend(geom::parse_contours(&read(path)?)?);
    }
    if let Some(text) = &cli.alarm_pixels {
        app.alarm.extend(geom::parse_points(text)?);
    }
    if let Some(path) = &cli.alarm_pixels_file {
        app.alarm.extend(geom::parse_points(&read(path)?)?);
    }
    if !app.ignore.is_empty() {
        println!("-ic \"{}\"", geom::format_contours(&app.ignore));
    }
    if !app.alarm.is_empty() {
        println!("-ap \"{}\"", geom::format_points(&app.alarm));
    }
    Ok(app)
}

/// Resolutions xrandr marks as active, e.g. "1920x1080     60.00*+".
fn parse_xrandr(text: &str) -> Vec<(i32, i32)> {
    text.lines()
        .filter(|l| l.contains('*'))
        .filter_map(|l| {
            let (w, h) = l.split_whitespace().next()?.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .filter(|&(w, h)| w > 0 && h > 0)
        .collect()
}

fn detect_screen(index: usize, fallback: (i32, i32)) -> (i32, i32) {
    let found = Command::new("xrandr")
        .output()
        .ok()
        .map(|o| parse_xrandr(&String::from_utf8_lossy(&o.stdout)))
        .and_then(|list| list.get(index).copied());
    match found {
        Some(size) => size,
        None => {
            eprintln!("warning: could not detect the screen size");
            fallback
        }
    }
}

fn source_kind(cli: &Cli) -> SourceKind {
    if cli.test {
        SourceKind::Test(TestConfig {
            width: cli.test_width,
            height: cli.test_height,
            all_move: cli.test_motion == TestMotion::All,
        })
    } else {
        // clap guarantees the credentials unless a custom URL is given.
        SourceKind::Rtsp(RtspConfig {
            ip: cli.ip.clone().unwrap_or_default(),
            username: cli.username.clone().unwrap_or_default(),
            password: cli.password.clone().unwrap_or_default(),
            subtype: cli.subtype,
            url: cli.url.clone(),
            hwaccel: cli.hwaccel == HwAccel::Auto,
        })
    }
}

/// Which camera streams need to be running.
fn wanted_streams(app: &App, cli: &Cli) -> [bool; 9] {
    let mut wanted = [false; 9];
    if let Some(ch) = app.focus {
        wanted[usize::from(ch)] = true;
        return wanted;
    }
    if !cli.low_cpu_mode() {
        return [true; 9];
    }
    wanted[0] = true;
    if cli.low_cpu_hq_motion == 1 || cli.low_cpu_hq_motion_dual == 1 {
        wanted[usize::from(app.current)] = true;
        if cli.low_cpu_hq_motion_dual == 1
            && let Some(p) = app.previous
        {
            wanted[usize::from(p)] = true;
        }
    }
    wanted
}

fn handle(input: Input, app: &mut App, screen: (i32, i32)) {
    // Drawing only makes sense while the detection frame fills the screen.
    let to_detection = |p: Pt, app: &App| {
        let (w, h) = if app.focus.is_some() {
            screen
        } else {
            (MOSAIC_W, MOSAIC_H)
        };
        let scale = |v: i32, to: i32, from: i32| {
            (i64::from(v) * i64::from(to) / i64::from(from.max(1))) as i32
        };
        (app.view() == View::Detection).then(|| Pt {
            x: scale(p.x, w, screen.0),
            y: scale(p.y, h, screen.1),
        })
    };
    match input {
        Input::Quit => app.quit = true,
        Input::Key(key) => {
            if let Some(action) = keys::action(key) {
                app.apply(action);
            }
        }
        Input::Mouse(p) => app.mouse = to_detection(p, app),
        Input::Click(p) => {
            app.mouse = to_detection(p, app);
            app.apply(Action::AddContourPoint);
        }
    }
}

/// Opens the Linux framebuffer as the output.
#[cfg(target_os = "linux")]
fn open_framebuffer(device: &str) -> Result<(Box<dyn Output>, (i32, i32))> {
    let fb = output::fb::Framebuffer::open(device)?;
    let size = fb.size();
    Ok((Box::new(fb), size))
}

#[cfg(not(target_os = "linux"))]
fn open_framebuffer(_device: &str) -> Result<(Box<dyn Output>, (i32, i32))> {
    bail!("--fb only exists on Linux")
}

#[cfg(unix)]
fn hangup_ignored() -> bool {
    // SAFETY: only reads the current disposition into a zeroed struct.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGHUP, std::ptr::null(), &mut old) == 0
            && old.sa_sigaction == libc::SIG_IGN
    }
}

#[cfg(not(unix))]
fn hangup_ignored() -> bool {
    false
}

fn run(cli: Cli) -> Result<()> {
    ffmpeg_next::init().context("cannot initialise FFmpeg")?;
    ffmpeg_next::log::set_level(ffmpeg_next::log::Level::Fatal);

    let state = initial_state(&cli)?;
    let focus_area = cli
        .focus_channel_area
        .as_deref()
        .map(geom::parse_area)
        .transpose()?;

    let quit = Arc::new(AtomicBool::new(false));
    {
        // SIGINT, SIGTERM and SIGHUP all leave through the normal cleanup.
        let quit = quit.clone();
        let ignore_hangup = hangup_ignored();
        ctrlc::set_handler(move || quit.store(true, Ordering::Relaxed))?;
        if ignore_hangup {
            // Started with nohup: keep surviving the terminal closing.
            // SAFETY: installing the standard "ignore" disposition.
            #[cfg(unix)]
            unsafe {
                libc::signal(libc::SIGHUP, libc::SIG_IGN)
            };
        }
    }

    let hub = Arc::new(Hub::default());
    let view_watchers = Arc::new(AtomicUsize::new(0));
    if let Some(addr) = cli.web {
        let cfg = web::WebConfig {
            addr,
            token: cli.web_token.clone(),
            fps: cli.web_fps,
        };
        let addr = web::start(cfg, hub.clone(), view_watchers.clone())?;
        let hint = if cli.web_token.is_some() {
            "?token=<your token>"
        } else {
            ""
        };
        println!("web stream on http://{addr}/{hint}");
    }

    let mut window_size = (cli.width, cli.height);
    if cli.detect {
        window_size = detect_screen(cli.resolution, window_size);
    }
    if cli.ignore_alarm_make {
        // One screen pixel per detection pixel.
        window_size = (MOSAIC_W, MOSAIC_H);
    }
    // Opened last: from here on the console may be in graphics or raw mode.
    let (mut output, screen): (Box<dyn Output>, _) = if let Some(device) = &cli.fb {
        open_framebuffer(device)?
    } else if cli.headless {
        (Box::new(Headless(Terminal::new()?)), window_size)
    } else {
        (
            Box::new(Window::new(cli.fullscreen, window_size.0, window_size.1)?),
            window_size,
        )
    };
    output::fix_newlines();

    let low_cpu = cli.low_cpu_mode();
    let renderer = Renderer {
        width: screen.0,
        height: screen.1,
        low_cpu,
        frozen_after: (cli.frozen_ms > 0).then(|| Duration::from_millis(cli.frozen_ms)),
    };
    let app = Arc::new(Mutex::new(state));
    let mut sources = Sources::new(
        source_kind(&cli),
        hub.clone(),
        source::FpsPlan::new(cli.fps, &cli.fps_cam),
    );
    let stop_detector = Arc::new(AtomicBool::new(false));
    let detector = {
        let settings = detect::DetectSettings {
            min_area: cli.area,
            min_rect_area: cli.rarea,
            screen,
            focus_area,
            focus_sound: cli.focus_channel_sound == 1,
            pause: u64::try_from(cli.sleep_ms_motion)
                .ok()
                .map(Duration::from_millis),
        };
        let (app, hub, stop) = (app.clone(), hub.clone(), stop_detector.clone());
        std::thread::spawn(move || detect::run(settings, &app, &hub, &stop))
    };

    let result = (|| -> Result<()> {
        while !quit.load(Ordering::Relaxed) {
            let started = Instant::now();
            let inputs = output.poll()?;
            // Render from a snapshot so the detector is never kept waiting.
            let snapshot = {
                let mut a = lock(&app);
                for input in inputs {
                    handle(input, &mut a, screen);
                }
                a.tick(Instant::now());
                a.clone()
            };
            if snapshot.quit {
                break;
            }
            sources.set_active(wanted_streams(&snapshot, &cli));
            let frame = renderer.render(&snapshot, &hub)?;
            output.present(&frame)?;
            if view_watchers.load(Ordering::Relaxed) > 0 {
                hub.view.publish(frame);
            }
            if detector.is_finished() {
                bail!("motion detection stopped");
            }
            let period = match u64::try_from(cli.sleep_ms_draw) {
                Ok(ms) => Duration::from_millis(ms),
                Err(_) => {
                    let ch = if low_cpu { 0 } else { snapshot.current };
                    let ch = snapshot.focus.unwrap_or(ch);
                    let fps = hub.cameras[usize::from(ch)].fps().unwrap_or(25.0);
                    Duration::from_secs_f64(1.0 / fps.clamp(5.0, 60.0))
                }
            };
            // Long periods are sliced so keys and signals stay responsive.
            while !quit.load(Ordering::Relaxed) {
                let left = period.saturating_sub(started.elapsed());
                if left.is_zero() {
                    break;
                }
                std::thread::sleep(left.min(Duration::from_millis(50)));
                if left > Duration::from_millis(100) {
                    let inputs = output.poll()?;
                    if !inputs.is_empty() {
                        let mut a = lock(&app);
                        for input in inputs {
                            handle(input, &mut a, screen);
                        }
                        break;
                    }
                }
            }
        }
        Ok(())
    })();

    stop_detector.store(true, Ordering::Relaxed);
    let detected = detector.join();
    drop(sources);
    // Restores the console or terminal before any error is printed.
    drop(output);
    match detected {
        Ok(Err(e)) => Err(e.context("motion detection failed")),
        Err(_) => bail!("motion detection crashed"),
        Ok(Ok(())) => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cli(extra: &str) -> Cli {
        Cli::parse_from(
            format!("dcmk --test {extra}")
                .split_whitespace()
                .map(str::to_string),
        )
    }

    #[test]
    fn streams_follow_the_mode() {
        let c = cli("");
        assert_eq!(wanted_streams(&initial_state(&c).unwrap(), &c), [true; 9]);
        let c = cli("--focus_channel 3");
        let w = wanted_streams(&initial_state(&c).unwrap(), &c);
        assert_eq!(w.iter().filter(|&&b| b).count(), 1);
        assert!(w[3]);
        let c = cli("--low_cpu 1 --low_cpu_hq_motion_dual 1");
        let mut a = initial_state(&c).unwrap();
        a.apply(Action::Channel(4));
        let w = wanted_streams(&a, &c);
        assert!(w[0] && w[4] && w[1] && !w[2]);
        let c = cli("--low_cpu_hq_motion 1");
        let w = wanted_streams(&initial_state(&c).unwrap(), &c);
        assert_eq!(w.iter().filter(|&&b| b).count(), 2);
    }

    #[test]
    fn reads_xrandr_output() {
        let out = "Screen 0:\nHDMI-1 connected\n   1920x1080     60.00*+  50.00\n   1280x720      60.00\n   2560x1440     59.9*\n";
        assert_eq!(parse_xrandr(out), [(1920, 1080), (2560, 1440)]);
    }
}
