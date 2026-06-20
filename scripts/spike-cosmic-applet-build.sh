#!/bin/bash
# spike: 宇上 build cosmic-applet-agentx
# 执行位置：宇上（example-server-01）
# 用途：COSMIC 路线 spike 地基验证 — libcosmic applet build 可行性

set -e

REPO_DIR="/home/agentnet/agentos-x-spike"
APPLET_DIR="$REPO_DIR/apps/cosmic-applet-agentx"

export PATH="/home/agentnet/.cargo/bin:$PATH"
export CARGO_NET_GIT_FETCH_WITH_CLI=true

echo "=== [spike] 宇上 cosmic-applet-agentx build 验证 ==="
echo "rust: $(rustc --version)"
echo "cargo: $(cargo --version)"
echo ""

# 安装 build deps（非交互）
echo "=== [1/4] 检查并安装 build deps ==="
sudo apt-get install -y -q \
    libdbus-1-dev \
    libpipewire-0.3-dev \
    libwayland-dev \
    libxkbcommon-dev \
    libudev-dev \
    libseat-dev \
    libinput-dev \
    libgbm-dev \
    libdrm-dev \
    clang \
    cmake \
    pkg-config \
    2>&1 | tail -5

echo ""
echo "=== [2/4] 进入 applet crate 目录 ==="
cd "$APPLET_DIR"
echo "pwd: $(pwd)"
echo "Cargo.toml exists: $(ls Cargo.toml)"

echo ""
echo "=== [3/4] cargo build (release) ==="
# 只 build 这个 crate，不 build 整个 workspace（避免 linux-only 其他 crate 拉进来）
cargo build --release -p cosmic-applet-agentx 2>&1
BUILD_EXIT=$?

echo ""
if [ $BUILD_EXIT -eq 0 ]; then
    echo "=== [4/4] BUILD SUCCEEDED ==="
    ls -lh "$REPO_DIR/target/release/cosmic-applet-agentx"
    echo ""
    echo "=== 验证：file 类型 ==="
    file "$REPO_DIR/target/release/cosmic-applet-agentx"
    echo ""
    echo "=== ldd 动态依赖（wayland/egl/drm 检查）==="
    ldd "$REPO_DIR/target/release/cosmic-applet-agentx" | grep -E "wayland|egl|drm|dbus" || echo "(无匹配·静态链接?)"
    echo ""
    echo "SPIKE RESULT: libcosmic applet 可 build ✓"
else
    echo "=== [4/4] BUILD FAILED (exit $BUILD_EXIT) ==="
    echo "SPIKE RESULT: build 失败，见上方错误"
    exit $BUILD_EXIT
fi
