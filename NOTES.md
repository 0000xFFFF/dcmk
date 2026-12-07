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
