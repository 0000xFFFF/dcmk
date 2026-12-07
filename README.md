# dcmk - dahua camera motion kiosk

Motion detection kiosk for Dahua cameras. A Rust rebuild of
[dahua_camera_motion](https://github.com/0000xFFFF/dahua_camera_motion).

For the project to function correctly, you must enable **Channel 0** and **RTSP** in your Dahua web portal settings.


## Connecting...

![test](assets/preview/connecting.png)

<p align="center">
  <i>This is what the default layout looks like (there are more!).</i>
</p>

## Zoom on motion

By default we zoom on the camera that has the largest detected motion.

![test](assets/preview/motion_zoom_largest.gif)
<p align="center">
  <i>Not real camera footage! (for privacy reasons) (--test footage)</i>
</p>

Motion detection is done on camera 0 (dahua makes a 704x576 mosaic of all 8 cameras on it).

![test](assets/preview/mosaic.jpeg)
<p align="center">
  <i>Mosaic.</i>
</p>


Instead of running motion detection on all 8 individual 1920×1080 streams (16,588,800 pixels in total), we perform detection exclusively on channel 0 (the mosaic). When motion is detected in a specific area of the mosaic, we identify the corresponding camera and display its full-resolution 1920×1080 stream for viewing. For example, motion detected in the top-left corner of the mosaic identifies camera 1, whose full-resolution stream is then displayed.

Test with ffplay if you can play the stream:
```bash
ffplay -rtsp_transport tcp "rtsp://username:password@device_ip:554/cam/realmonitor?channel=0&subtype=0"
```

---

## Frozen streams

![test](assets/preview/stream_frozen.png)
<p align="center">
  <i>Example of real footage.</i>
</p>


A camera that has delivered no new frame for 2 seconds keeps showing its last
picture, with a red warning triangle, "STREAM FROZEN" and the time without
frames drawn over it at 50% opacity. The warning disappears when frames resume.


---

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

# install to /usr/local/bin
./install.sh
# OR install to rust bin
cargo install --path .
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

## Kiosk with cage (recommended)

The intended way to run this is on a dedicated screen is the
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


## Ignore areas and alarm pixels

### Ignore areas

Ignore areas (contours) allow you to mask specific regions of the mosaic image before it is passed to the motion detector. Any motion within these regions is ignored.

This is useful for filtering out sources of unwanted motion, such as trees moving in the wind, which could otherwise repeatedly trigger motion detection and cause the application to switch to that camera.

![test](assets/preview/ignore.gif)

Controls:
- Click anywhere to display pixel coordinates in the terminal.
- Press `c` to add a contour point.
- Press `v` to close and finalize the current contour.
- Press `b` to clear all ignore areas.

### Alarm pixels

Alarm pixels allow you to designate specific pixels within the motion detection area that trigger a sound when motion is detected at their location.

(default sound is in: "assets/clicky-8-bit-sfx.wav")

This is useful for monitoring specific points of interest, such as doors or entrances, within a camera's field of view.

![test](assets/preview/alarm.gif)

Controls:
- Press `x` to place an alarm pixel.
- Press `z` to clear all alarm pixels.

Run this to make them:
```sh
dcmk --test -iamake
```

- Keep track of what is being printed to terminal `-ic` is ignore contours and `-ap` for alarm pixels, use those arguments to start your config.


Coordinates are in the 704x576 mosaic, so values from the C++ version still apply. With
`--focus_channel` they are in screen coordinates (not mosaic).

