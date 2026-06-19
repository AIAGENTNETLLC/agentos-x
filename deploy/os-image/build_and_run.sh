#!/usr/bin/env bash
# 在宇(Linux)构建 AgentX-OS 容器镜像并验证 AgentX 真当 PID1。
# 用法：在 产品线/AGENT X/代码 目录下 bash deploy/os-image/build_and_run.sh
set -euo pipefail

CODE_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
IMG_DIR="$CODE_DIR/deploy/os-image"
cd "$CODE_DIR"

echo "== 1. 宇 host cargo build --release agentx =="
~/.cargo/bin/cargo build --release -p agentx-cli

echo "== 2. 拷贝二进制进镜像上下文 =="
cp target/release/agentx "$IMG_DIR/agentx"

echo "== 3. docker build AgentX-OS 镜像 =="
docker build -t agentx-os:demo "$IMG_DIR"

echo "== 4. 跑容器(AgentX 当 PID1)·10s 后看日志+确认 PID1 =="
cid=$(docker run -d agentx-os:demo)
sleep 10
echo "--- 容器内进程树(agentx 应是 PID 1) ---"
docker exec "$cid" ps -eo pid,ppid,comm | head -15 || docker top "$cid"
echo "--- agentx-init 日志(boot + heartbeat + 自愈) ---"
docker logs "$cid" 2>&1 | tail -20
echo "== 5. docker stop(SIGTERM)→验优雅关停 =="
docker stop -t 5 "$cid" >/dev/null
docker logs "$cid" 2>&1 | tail -5
docker rm "$cid" >/dev/null
echo "== 完成 =="
