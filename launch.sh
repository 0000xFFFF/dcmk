#!/bin/bash
# Runs dcmk fullscreen on its own in the cage kiosk compositor.
# Run it from the project folder, after `cargo build --release`.
cd "$(dirname "$0")" || exit 1

# Invisible mouse pointer for cage itself (dcmk --hide-cursor covers the app).
export XCURSOR_PATH="$PWD/assets/cursors"
export XCURSOR_THEME=blank
export XCURSOR_SIZE=1
export QT_QPA_PLATFORM=wayland

exec cage -- sh -c '
    sleep 1
    wlr-randr --output DP-3 --off
    target/release/dcmk --test --fullscreen --hide-cursor --width 1920 --height 1080
'
