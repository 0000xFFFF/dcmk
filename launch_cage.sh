#!/bin/bash
cd "$(dirname "$0")" || exit 1

export QT_QPA_PLATFORM=wayland

exec cage -s -- sh -c '
    sleep 1
    wlr-randr --output DP-3 --off
    target/release/dcmk --test --fullscreen --hide-cursor --width 1920 --height 1080
'
