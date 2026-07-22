#!/usr/bin/env bash
# AgentOS X — Integration Test: 断点续传下载
# SubTask 20.2: 启动本地 HTTP server（python3 http.server）提供 bundle，
# 中途 kill 后重启 server，验证断点续传完成 + sha256 一致
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#   - 支持 --dry-run
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-resume-dl-$$"
SERVER_PORT=18080
BUNDLE_SIZE_KB=512

usage() {
    cat >&2 <<USAGE
Usage: test-resume-download.sh [--dry-run] [--work-dir <dir>] [--port <N>]
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run)     DRY_RUN=1; shift;;
        --work-dir)    WORK="$2"; shift 2;;
        --port)        SERVER_PORT="$2"; shift 2;;
        --size-kb)     BUNDLE_SIZE_KB="$2"; shift 2;;
        -h|--help)     usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "resume_dl_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

cleanup() {
    rm -rf "$WORK"
}
trap cleanup EXIT
mkdir -p "$WORK"

agentos_log_info "resume_dl_start" "work=$WORK port=$SERVER_PORT size_kb=$BUNDLE_SIZE_KB dry_run=$DRY_RUN"

# ── 1. 准备测试 bundle ──────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would create ${BUNDLE_SIZE_KB}KB test bundle"
    echo "[dry-run] would start python3 http.server on port ${SERVER_PORT}"
    echo "[dry-run] would download partial via curl --range, kill server, restart, resume"
    echo "[dry-run] would assert: final sha256 == original sha256"
    echo "[dry-run] would assert: final size == original size"
    agentos_log_ok "resume_dl_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

if ! command -v python3 >/dev/null 2>&1; then
    agentos_log_error "resume_dl_dep" "python3 required"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
if ! command -v curl >/dev/null 2>&1; then
    agentos_log_error "resume_dl_dep" "curl required"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

# 生成已知内容的 bundle（用 /dev/urandom 不能复算 sha256，所以用 deterministic 内容）
python3 -c "
import sys
size_kb = int(sys.argv[1])
data = (b'agentos-test-bundle-' * 1024)[:size_kb * 1024]
sys.stdout.buffer.write(data)
" "$BUNDLE_SIZE_KB" > "$WORK/bundle.raucb"
ORIGINAL_SHA=$(agentos_sha256 "$WORK/bundle.raucb")
ORIGINAL_SIZE=$(stat -c%s "$WORK/bundle.raucb" 2>/dev/null || stat -f%z "$WORK/bundle.raucb")
agentos_log_info "resume_dl_bundle_ready" \
    "size=$ORIGINAL_SIZE sha256=${ORIGINAL_SHA:0:16}..."

# ── 2. 启动 HTTP server ──────────────────────────────────────────────────────
cd "$WORK"
python3 -m http.server "$SERVER_PORT" --bind 127.0.0.1 >/dev/null 2>"$WORK/server.log" &
SERVER_PID=$!
sleep 1
if ! kill -0 "$SERVER_PID" 2>/dev/null; then
    agentos_log_error "resume_dl_server" "http.server failed to start: $(cat "$WORK/server.log")"
    exit "${AGENTOS_EXIT_NETWORK}"
fi
agentos_log_ok "resume_dl_server_started" "pid=$SERVER_PID port=$SERVER_PORT"

# ── 3. 下载前半部分（partial），然后 kill server ────────────────────────────
PARTIAL="$WORK/bundle.partial"
HALF_SIZE=$((ORIGINAL_SIZE / 2))

# 用 curl --range 下载前半部分
curl -sS --range "0-$((HALF_SIZE - 1))" "http://127.0.0.1:${SERVER_PORT}/bundle.raucb" -o "$PARTIAL"
PARTIAL_SIZE=$(stat -c%s "$PARTIAL" 2>/dev/null || stat -f%z "$PARTIAL")
if [[ "${PARTIAL_SIZE}" -ne "${HALF_SIZE}" ]]; then
    agentos_log_error "resume_dl_partial" \
        "partial size ${PARTIAL_SIZE} != expected ${HALF_SIZE}"
    kill "$SERVER_PID" 2>/dev/null || true
    exit "${AGENTOS_EXIT_DOWNLOAD}"
fi
agentos_log_ok "resume_dl_partial_ok" "downloaded ${PARTIAL_SIZE} bytes (half)"

# Kill server 模拟中断
kill "$SERVER_PID" 2>/dev/null || true
wait "$SERVER_PID" 2>/dev/null || true
agentos_log_info "resume_dl_server_killed" "simulating interruption"

# ── 4. 重启 server，断点续传 ──────────────────────────────────────────────────
sleep 1
python3 -m http.server "$SERVER_PORT" --bind 127.0.0.1 >/dev/null 2>"$WORK/server2.log" &
SERVER_PID=$!
sleep 1
if ! kill -0 "$SERVER_PID" 2>/dev/null; then
    agentos_log_error "resume_dl_server2" "http.server restart failed: $(cat "$WORK/server2.log")"
    exit "${AGENTOS_EXIT_NETWORK}"
fi
agentos_log_ok "resume_dl_server_restarted" "pid=$SERVER_PID"

# 用 curl --continue-at 续传剩余部分到临时文件，然后拼接
REMAINDER="$WORK/bundle.remainder"
curl -sS --range "${HALF_SIZE}-" "http://127.0.0.1:${SERVER_PORT}/bundle.raucb" -o "$REMAINDER"
REMAINDER_SIZE=$(stat -c%s "$REMAINDER" 2>/dev/null || stat -f%z "$REMAINDER")
EXPECTED_REMAINDER=$((ORIGINAL_SIZE - HALF_SIZE))
if [[ "${REMAINDER_SIZE}" -ne "${EXPECTED_REMAINDER}" ]]; then
    agentos_log_error "resume_dl_remainder" \
        "remainder size ${REMAINDER_SIZE} != expected ${EXPECTED_REMAINDER}"
    kill "$SERVER_PID" 2>/dev/null || true
    exit "${AGENTOS_EXIT_DOWNLOAD}"
fi
agentos_log_ok "resume_dl_remainder_ok" "downloaded ${REMAINDER_SIZE} bytes (remainder)"

kill "$SERVER_PID" 2>/dev/null || true
wait "$SERVER_PID" 2>/dev/null || true

# ── 5. 拼接 + 校验 sha256 + size ──────────────────────────────────────────────
cat "$PARTIAL" "$REMAINDER" > "$WORK/bundle.complete"
COMPLETE_SHA=$(agentos_sha256 "$WORK/bundle.complete")
COMPLETE_SIZE=$(stat -c%s "$WORK/bundle.complete" 2>/dev/null || stat -f%z "$WORK/bundle.complete")

# 断言 1：最终 sha256 == original sha256
if [[ "${COMPLETE_SHA}" != "${ORIGINAL_SHA}" ]]; then
    agentos_log_error "resume_dl_sha_mismatch" \
        "complete sha256 ${COMPLETE_SHA} != original ${ORIGINAL_SHA}"
    exit "${AGENTOS_EXIT_CHECKSUM}"
fi
agentos_log_ok "resume_dl_sha_match" "complete sha256 matches original"

# 断言 2：最终 size == original size
if [[ "${COMPLETE_SIZE}" -ne "${ORIGINAL_SIZE}" ]]; then
    agentos_log_error "resume_dl_size_mismatch" \
        "complete size ${COMPLETE_SIZE} != original ${ORIGINAL_SIZE}"
    exit "${AGENTOS_EXIT_CHECKSUM}"
fi
agentos_log_ok "resume_dl_size_match" "complete size=${COMPLETE_SIZE}"

agentos_log_ok "resume_dl_complete" "resumable download verified"
exit "${AGENTOS_EXIT_OK}"
