//! RTSP input through FFmpeg, decoding on the GPU with VAAPI when possible.

use std::cell::Cell;
use std::ffi::CString;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use ffmpeg_next::format::Pixel;
use ffmpeg_next::format::context::Input;
use ffmpeg_next::software::scaling;
use ffmpeg_next::util::frame::video::Video;
use ffmpeg_next::{Error, Packet, codec, ffi, media, threading};
use opencv::core::{self, Mat, Scalar};
use opencv::prelude::*;

use super::sleep_unless;

const RETRY: Duration = Duration::from_secs(5);
/// A connection that delivers nothing for this long is dropped and reopened.
const STALL: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct RtspConfig {
    pub ip: String,
    pub username: String,
    pub password: String,
    pub subtype: u8,
    /// Replaces the Dahua URL; `{channel}` and `{subtype}` are substituted.
    pub url: Option<String>,
    pub hwaccel: bool,
}

impl RtspConfig {
    pub fn url(&self, channel: u8) -> String {
        // The mosaic only exists as the main stream.
        let subtype = if channel == 0 { 0 } else { self.subtype };
        match &self.url {
            Some(t) => t
                .replace("{channel}", &channel.to_string())
                .replace("{subtype}", &subtype.to_string()),
            None => format!(
                "rtsp://{}:{}@{}:554/cam/realmonitor?channel={channel}&subtype={subtype}",
                self.username, self.password, self.ip
            ),
        }
    }
}

/// Lets FFmpeg abort blocking calls when we want to stop or the stream stalls.
struct Watch<'a> {
    stop: &'a AtomicBool,
    start: Instant,
    last_progress_ms: AtomicU64,
}

impl Watch<'_> {
    fn progress(&self) {
        let now = self.start.elapsed().as_millis() as u64;
        self.last_progress_ms.store(now, Ordering::Relaxed);
    }

    fn expired(&self) -> bool {
        let quiet = (self.start.elapsed().as_millis() as u64)
            .saturating_sub(self.last_progress_ms.load(Ordering::Relaxed));
        self.stop.load(Ordering::Relaxed) || quiet > STALL.as_millis() as u64
    }
}

unsafe extern "C" fn interrupt(opaque: *mut libc::c_void) -> libc::c_int {
    // SAFETY: opaque is the `Watch` that outlives the format context.
    let watch = unsafe { &*opaque.cast::<Watch>() };
    libc::c_int::from(watch.expired())
}

fn open(url: &str, watch: &Watch) -> Result<Input> {
    let url = CString::new(url).context("URL contains a zero byte")?;
    let options = [
        (c"rtsp_transport", c"tcp"),
        (c"buffer_size", c"1024000"),
        (c"max_delay", c"500000"),
        (c"fflags", c"nobuffer"),
        (c"flags", c"low_delay"),
    ];
    // SAFETY: standard avformat open sequence. avformat_open_input frees the
    // context itself on failure; afterwards `Input` owns it.
    unsafe {
        let mut ctx = ffi::avformat_alloc_context();
        ensure!(!ctx.is_null(), "out of memory");
        (*ctx).interrupt_callback = ffi::AVIOInterruptCB {
            callback: Some(interrupt),
            opaque: ptr::from_ref(watch).cast_mut().cast(),
        };
        let mut dict = ptr::null_mut();
        for (k, v) in options {
            ffi::av_dict_set(&mut dict, k.as_ptr(), v.as_ptr(), 0);
        }
        let code = ffi::avformat_open_input(&mut ctx, url.as_ptr(), ptr::null(), &mut dict);
        ffi::av_dict_free(&mut dict);
        if code < 0 {
            bail!("cannot open stream: {}", Error::from(code));
        }
        let code = ffi::avformat_find_stream_info(ctx, ptr::null_mut());
        if code < 0 {
            ffi::avformat_close_input(&mut ctx);
            bail!("cannot read stream info: {}", Error::from(code));
        }
        Ok(Input::wrap(ctx))
    }
}

/// Picks VAAPI if the decoder offers it, otherwise the first software format.
unsafe extern "C" fn pick_format(
    _: *mut ffi::AVCodecContext,
    list: *const ffi::AVPixelFormat,
) -> ffi::AVPixelFormat {
    // SAFETY: FFmpeg passes a list terminated by AV_PIX_FMT_NONE.
    unsafe {
        let mut software = ffi::AVPixelFormat::AV_PIX_FMT_NONE;
        let mut p = list;
        while *p != ffi::AVPixelFormat::AV_PIX_FMT_NONE {
            if *p == ffi::AVPixelFormat::AV_PIX_FMT_VAAPI {
                return *p;
            }
            let desc = ffi::av_pix_fmt_desc_get(*p);
            if software == ffi::AVPixelFormat::AV_PIX_FMT_NONE
                && !desc.is_null()
                && (*desc).flags & ffi::AV_PIX_FMT_FLAG_HWACCEL as u64 == 0
            {
                software = *p;
            }
            p = p.add(1);
        }
        software
    }
}

/// Attaches a VAAPI device to the decoder. Returns false if there is none.
fn enable_vaapi(context: &mut codec::context::Context) -> bool {
    // SAFETY: called before the decoder is opened; the codec context takes
    // ownership of the device reference and frees it.
    unsafe {
        let mut device = ptr::null_mut();
        let code = ffi::av_hwdevice_ctx_create(
            &mut device,
            ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI,
            ptr::null(),
            ptr::null_mut(),
            0,
        );
        if code < 0 {
            return false;
        }
        let ctx = context.as_mut_ptr();
        (*ctx).hw_device_ctx = device;
        (*ctx).get_format = Some(pick_format);
    }
    true
}

/// Copies a decoded frame from GPU memory.
fn download(hw: &Video) -> Result<Video> {
    let mut sw = Video::empty();
    // SAFETY: both are valid AVFrames; FFmpeg allocates the destination.
    let code = unsafe { ffi::av_hwframe_transfer_data(sw.as_mut_ptr(), hw.as_ptr(), 0) };
    ensure!(code >= 0, "GPU download failed: {}", Error::from(code));
    Ok(sw)
}

#[derive(Default)]
struct Converter {
    scaler: Option<(Pixel, u32, u32, scaling::Context)>,
    bgr: Option<Video>,
}

impl Converter {
    fn convert(&mut self, frame: &Video) -> Result<Mat> {
        let (format, w, h) = (frame.format(), frame.width(), frame.height());
        ensure!(w > 0 && h > 0, "empty video frame");
        if !matches!(&self.scaler, Some((f, sw, sh, _)) if (*f, *sw, *sh) == (format, w, h)) {
            let scaler =
                scaling::Context::get(format, w, h, Pixel::BGR24, w, h, scaling::Flags::BILINEAR)?;
            self.scaler = Some((format, w, h, scaler));
            self.bgr = None;
        }
        let bgr = self.bgr.get_or_insert_with(Video::empty);
        let (.., scaler) = self.scaler.as_mut().ok_or_else(|| anyhow!("no scaler"))?;
        scaler.run(frame, bgr)?;

        let mut mat =
            Mat::new_rows_cols_with_default(h as i32, w as i32, core::CV_8UC3, Scalar::all(0.0))?;
        let (row, stride) = (w as usize * 3, bgr.stride(0));
        let src = bgr.data(0);
        for (y, dst) in mat.data_bytes_mut()?.chunks_exact_mut(row).enumerate() {
            let line = src
                .get(y * stride..y * stride + row)
                .context("short video frame")?;
            dst.copy_from_slice(line);
        }
        Ok(mat)
    }
}

/// Plays one connection until it fails or `stop` is set.
fn play(
    cfg: &RtspConfig,
    channel: u8,
    fps: Option<f64>,
    stop: &AtomicBool,
    publish: &impl Fn(Mat),
) -> Result<()> {
    // Frames that arrive faster than the limit are decoded (needed for the
    // codec to stay in sync) but neither converted nor published.
    let min_gap = fps.map(|f| Duration::from_secs_f64(1.0 / f));
    let mut last_publish: Option<Instant> = None;
    let watch = Watch {
        stop,
        start: Instant::now(),
        last_progress_ms: AtomicU64::new(0),
    };
    // Declared after `watch`, so it is dropped first.
    let mut input = open(&cfg.url(channel), &watch)?;
    let stream = input
        .streams()
        .best(media::Type::Video)
        .context("no video stream")?;
    let index = stream.index();
    let mut context = codec::context::Context::from_parameters(stream.parameters())?;
    context.set_threading(threading::Config {
        kind: threading::Type::Slice,
        ..Default::default()
    });
    let vaapi = cfg.hwaccel && enable_vaapi(&mut context);
    let mut decoder = context.decoder().video()?;

    let mut converter = Converter::default();
    let mut decoded = Video::empty();
    let mut announced = false;
    let mut errors = 0;
    while !stop.load(Ordering::Relaxed) {
        let mut packet = Packet::empty();
        packet.read(&mut input).context("stream ended")?;
        if packet.stream() != index {
            continue;
        }
        // A damaged packet is normal on a network stream; many in a row is not.
        if decoder.send_packet(&packet).is_err() {
            errors += 1;
            ensure!(errors < 100, "decoder keeps failing");
            continue;
        }
        while decoder.receive_frame(&mut decoded).is_ok() {
            errors = 0;
            watch.progress();
            if let (Some(gap), Some(last)) = (min_gap, last_publish)
                && last.elapsed() < gap
            {
                continue;
            }
            last_publish = Some(Instant::now());
            let hardware = decoded.format() == Pixel::VAAPI;
            let mat = if hardware {
                converter.convert(&download(&decoded)?)?
            } else {
                converter.convert(&decoded)?
            };
            if !announced {
                announced = true;
                let how = if hardware {
                    "VAAPI"
                } else if vaapi {
                    "software (VAAPI does not support this stream)"
                } else {
                    "software"
                };
                println!(
                    "camera {channel}: {}x{}, {how} decoding",
                    mat.cols(),
                    mat.rows()
                );
            }
            publish(mat);
        }
    }
    Ok(())
}

pub fn run(
    cfg: &RtspConfig,
    channel: u8,
    fps: Option<f64>,
    stop: &AtomicBool,
    publish: impl Fn(Mat),
) {
    let mut reported = String::new();
    while !stop.load(Ordering::Relaxed) {
        let delivered = Cell::new(false);
        let result = play(cfg, channel, fps, stop, &|mat| {
            delivered.set(true);
            publish(mat);
        });
        if let Err(e) = result
            && !stop.load(Ordering::Relaxed)
        {
            // The URL is deliberately not printed: it contains the password.
            let message = format!("{e:#}");
            // A camera that stays offline is reported once, not on every retry.
            if delivered.get() || message != reported {
                eprintln!(
                    "camera {channel}: {message}; retrying every {}s",
                    RETRY.as_secs()
                );
                reported = message;
            }
        }
        sleep_unless(stop, RETRY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_dahua_and_custom_urls() {
        let mut cfg = RtspConfig {
            ip: "10.0.0.2".into(),
            username: "u".into(),
            password: "p".into(),
            subtype: 1,
            url: None,
            hwaccel: false,
        };
        assert_eq!(
            cfg.url(3),
            "rtsp://u:p@10.0.0.2:554/cam/realmonitor?channel=3&subtype=1"
        );
        assert!(cfg.url(0).ends_with("channel=0&subtype=0"));
        cfg.url = Some("rtsp://h/ch{channel}-{subtype}".into());
        assert_eq!(cfg.url(8), "rtsp://h/ch8-1");
    }
}
