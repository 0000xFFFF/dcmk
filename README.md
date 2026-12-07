# dcmk

Motion detection kiosk for Dahua cameras. A Rust rebuild of
[dahua_camera_motion](https://github.com/0000xFFFF/dahua_camera_motion).

## Requirements

Rust 1.88+, OpenCV 4 or 5, FFmpeg 5+, clang, ALSA.

```sh
# Arch
sudo pacman -S --needed rust clang pkgconf opencv ffmpeg alsa-lib qt6-base qt6-wayland vtk hdf5
# Ubuntu / Debian
sudo apt install clang libclang-dev pkg-config libopencv-dev \
    libavcodec-dev libavformat-dev libavutil-dev libswscale-dev libasound2-dev
# plus a current Rust from https://rustup.rs (the packaged one may be too old)
```

## Build

```sh
cargo build --release          # target/release/dcmk
cargo test
cargo install --path .         # optional
```

Without sound (no ALSA needed): `cargo build --release --no-default-features`

## Run

```sh
dcmk --test                                   # no cameras needed
dcmk -i <ip> -u <user> -p <password> -fs      # real cameras
DCMK_PASSWORD=<password> dcmk -i <ip> -u <user>   # keeps the password out of `ps`
```

All options: `dcmk --help`. The option names of the C++ version still work,
including `-ww`, `-dm`, `-fca` and friends.

## Test mode

`--test` replaces the cameras with eight animations plus the channel 0 mosaic.
Everything after the video input is the same code as with real cameras.

| Option | Default | |
|---|---|---|
| `--test-width` | 1920 | width of each simulated camera |
| `--test-height` | 1080 | height of each simulated camera |
| `--test-motion` | `turns` | `turns`: cameras 1 to 8 move for 6 s each, then 6 s of quiet. `all`: everything moves |

The mosaic is always 704x576, like the real one. Use `--width`/`--height` for
the window size.

Test mode does not exercise RTSP or hardware decoding.

## Kiosk with cage (recommended)

The intended way to run this on a dedicated screen is the
[cage](https://github.com/cage-kiosk/cage) Wayland kiosk compositor, which
runs one program fullscreen and nothing else. `launch.sh` does that:

```sh
exec cage -- sh -c '
    sleep 1
    wlr-randr --output DP-3 --off        # switch off monitors you do not want
    dcmk --fullscreen --hide-cursor ...
'
```

- `wlr-randr` (no arguments) lists the outputs; `--off` / `--on` enables or
  disables one. Cage fills the remaining output with the window.
- `QT_QPA_PLATFORM=wayland` makes OpenCV's Qt window use Wayland directly.
- The window is fullscreen and takes the size of the output, whatever
  `--width` and `--height` say.
- **Hiding the mouse pointer:** OpenCV cannot do it, so `--hide-cursor` makes
  a theme of invisible cursors and points `XCURSOR_PATH` / `XCURSOR_THEME` at
  it before the window opens. Cage draws the pointer itself and reads its theme
  from its own environment, so `launch.sh` also exports the variables in front
  of `cage` using the theme in `assets/cursors`. I could not test the pointer
  with a real mouse (only a headless cage), so if it still shows, say so.

Tried headless (`WLR_BACKENDS=headless cage -- dcmk --test --fullscreen`): the
window fills the output.

## Framebuffer (no X11 or Wayland)

```sh
dcmk --test --fb                # /dev/fb0
dcmk --test --fb /dev/fb1
```

The screen size and pixel format are read from the device and the picture fills
the screen.

* Run it from a text console (Ctrl+Alt+F3). A running desktop hides the output.
* Your user needs access to the device: `sudo usermod -aG video $USER`, then log in again.
* Tearing: the program asks the driver for a second page and flips between the
  two on the vertical blank (it prints `double buffered`). Drivers that refuse
  fall back to one page and wait for vsync before each frame (`single
  buffered`). Only tested against an emulated device, not on real hardware.
  Pixels are copied with a fast path for the usual 32 bit layouts.
* Keys are read from the terminal. Quit with `q` or Ctrl+C.
* There is no mouse, so make ignore areas in window mode.
* If the program is killed hard (`kill -9`, a driver crash) the console can stay
  black. Run `dcmk --test --fb` again and quit with `q` to restore it.
* Do not switch to another console while it runs: it keeps drawing over it.
* Over SSH it draws on the machine's own monitor, but cannot hide that console's cursor and text.

## Web stream

The web server is off by default. It only starts when you pass `--web`; setting a
token alone does not start it.

```sh
dcmk --test --web                                         # http://127.0.0.1:8080/
DCMK_WEB_TOKEN=<8+ chars> dcmk --test --web 0.0.0.0:8080  # http://<host>:8080/?token=...
```

The page shows the kiosk view, the mosaic or a single camera. Frames are JPEG
over a WebSocket at `/ws?source=view|0..8&token=...` (`--web-fps`, default 10,
at most 8 viewers). Combine with `--headless` to run without a screen.

There is **no encryption**: the token and video travel in the clear. Use it on a
trusted network, or put it behind a VPN or an HTTPS reverse proxy. A camera
that is not loaded (focus or low CPU mode) shows nothing.

## Keys

| Key | Action |
|---|---|
| `q` | quit |
| `1`-`8`, left/right | choose camera |
| `n` `a` `s` `k` `j`, up/down | layout: single, all, sorted, king, top |
| `m` `*` | motion detection |
| `l` `/` | zoom on motion |
| `i` PageUp | info text |
| `o` PageDown | minimap |
| `0` | full screen detector view |
| `f` `+` | full screen selected camera |
| `t` `.` | tour |
| `d` Enter | alarm pixels |
| `r` Backspace | reset |
| `c` or click, `v`, `b` | add contour point, close contour, clear |
| `x`, `z` | add alarm pixel, clear |
| `u` | multi motion on/off |

## Several cameras with motion

`--multi-motion` (toggle with `u`): when two or more cameras see motion, they are
shown together instead of only the biggest. Cameras are ranked by moving area;
the biggest takes the top left tile, which is the taller row when rows differ.

| Cameras | Rows |
|---|---|
| 1 | one full screen |
| 2 | 1 / 1 |
| 3 | 1 / 2 |
| 4 | 2 / 2 |
| 5 | 1 / 2 / 2 |
| 6 | 2 / 2 / 2 |
| 7 | 1 / 3 / 3 |
| 8 | 2 / 3 / 3 |

Try it with `dcmk --test --test-motion all --multi-motion`. A camera stays in the
layout for 3 s after its motion stops, like the single camera zoom.

## Frozen streams

A camera that has delivered no new frame for 2 seconds keeps showing its last
picture, with a red warning triangle, "STREAM FROZEN" and the time without
frames drawn over it at 50% opacity. The warning disappears when frames resume.

## Ignore areas and alarm pixels

```sh
dcmk --test -iamake
```

Click points (or press `c`), close each area with `v`, add alarm pixels with `x`.
The matching `-ic` and `-ap` arguments are printed. Coordinates are in the
704x576 mosaic, so values from the C++ version still apply. With
`--focus_channel` they are in screen coordinates.

## Differences from the C++ version

* Minimap, info text and status line are drawn again.
* Alarm pixels outside the picture are skipped instead of crashing.
* A dropped or stalled stream (10 s) is reconnected.
* The motion rectangle picks the camera by its center, not its top left corner.
* The first 10 frames only train the detector.
* A mosaic that is not 704x576 is scaled to that size for detection.
* `r` restores every switch to its startup (command line) value.
* `c` and clicking add contour points only in the full screen detector view.
* A missing or malformed ignore/alarm file stops the program with an error.
  `-ic` and `-icf` (or `-ap` and `-apf`) are combined.
* Images are processed on the CPU (no `UMat`/OpenCL). Video decoding uses VAAPI
  when available (`--hwaccel none` turns it off).
* Decoder threads are not pinned to CPU cores.
* The right arrow goes to the previous camera on every platform.

## Layout

| File | Contents |
|---|---|
| `src/app.rs` | state and rules (channel switching, tour, toggles) |
| `src/source/` | test animations and RTSP readers |
| `src/motion.rs`, `src/detect.rs` | detector and its thread |
| `src/render.rs` | layouts and overlays |
| `src/output/` | window, framebuffer, terminal |
| `src/web/` | web page and WebSocket |
