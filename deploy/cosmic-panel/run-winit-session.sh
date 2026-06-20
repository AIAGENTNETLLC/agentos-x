#!/bin/bash
# 无物理显示器时验证 COSMIC panel + AgentX applet 的 winit-nested session。
# weston(headless) -> cosmic-comp(winit) -> cosmic-bg + cosmic-panel + foot -> grim 截图。
# 真显示器接好时改用 KMS 后端做真 scanout（见 README）。
set -e
export XDG_RUNTIME_DIR=/run/user/$(id -u)
B=${COSMIC_BUILD:-$HOME/cosmic-build}
GRIM=$B/grim-src/build/grim   # 必须用支持 ext-image-copy 的 grim
OUT=${1:-/tmp/cosmic-winit.png}
export PATH=/usr/local/bin:$HOME/.local/bin:$PATH
export XDG_DATA_DIRS=$HOME/.local/share:/usr/share:/usr/local/share
pkill -f cosmic-comp; pkill -f cosmic-panel; pkill -f cosmic-bg; pkill -f weston; pkill -f foot; sleep 3
unset DISPLAY
bash "$(dirname "$0")/setup-panel-config.sh"
weston --backend=headless --width=2560 --height=1440 --socket=wayland-host --renderer=gl >/tmp/w.log 2>&1 &
sleep 5
WAYLAND_DISPLAY=wayland-host COSMIC_BACKEND=winit RUST_LOG=warn setsid \
  "$B/cosmic-comp/target/release/cosmic-comp" >/tmp/comp.log 2>&1 &
sleep 10
CD=$(ls -t $XDG_RUNTIME_DIR/wayland-* 2>/dev/null | grep -vE "lock|wayland-host|renderD" | head -1 | xargs -n1 basename)
export WAYLAND_DISPLAY=$CD
"$B/cosmic-bg/target/release/cosmic-bg" >/tmp/bg.log 2>&1 &
sleep 2
"$B/cosmic-panel/target/release/cosmic-panel" >/tmp/panel.log 2>&1 &
sleep 6
foot >/tmp/foot.log 2>&1 &
sleep 18
echo "panel=$(pgrep -fc cosmic-panel) applet=$(pgrep -fc applet-agentx) foot=$(pgrep -fc foot) comp=$(pgrep -fc cosmic-comp)"
"$GRIM" "$OUT"; echo "GRIM_EXIT=$? -> $OUT"
