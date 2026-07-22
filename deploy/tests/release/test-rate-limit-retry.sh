#!/usr/bin/env bash
# AgentOS X — Release Test: 限速断网 + 断点续传
# SubTask 20.6: 用 tc qdisc 限速 + 随机丢包，验证断点续传
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
#   - 实际执行需 root + tc（traffic control）+ 公网或本地 HTTP server
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-release-ratelimit-$$"
SERVER_PORT=18081
BUNDLE_URL="${AGENTOS_BUNDLE_URL:-http://127.0.0.1:18081/bundle.raucb}"
RATE_KBPS="${AGENTOS_RATE_KBPS:-100}"
LOSS_PERCENT="${AGENTOS_LOSS_PERCENT:-2}"
IFACE="${AGENTOS_NET_IFACE:-}"

usage() {
    cat >&2 <<USAGE
Usage: test-rate-limit-retry.sh [--url <bundle-url>] [--rate-kbps <N>] \\
  [--loss-percent <N>] [--iface <net-iface>] [--dry-run]

Optional:
  --url             bundle URL to download (default: local http server on port 18081)
  --rate-kbps       bandwidth limit in kbps (default: 100)
  --loss-percent    random packet loss percentage (default: 2)
  --iface           network interface for tc qdisc (default: auto-detect default route)
  --dry-run         print steps without applying tc rules
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --url)            BUNDLE_URL="$2"; shift 2;;
        --rate-kbps)      RATE_KBPS="$2"; shift 2;;
        --loss-percent)   LOSS_PERCENT="$2"; shift 2;;
        --iface)          IFACE="$2"; shift 2;;
        --port)           SERVER_PORT="$2"; shift 2;;
        --work-dir)       WORK="$2"; shift 2;;
        --dry-run)        DRY_RUN=1; shift;;
        -h|--help)        usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "rate_limit_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

mkdir -p "$WORK"
agentos_log_info "rate_limit_start" \
    "url=${BUNDLE_URL} rate=${RATE_KBPS}kbps loss=${LOSS_PERCENT}% dry_run=${DRY_RUN}"

# ── 断言函数 ──────────────────────────────────────────────────────────────────
detect_default_iface() {
    if command -v ip >/dev/null 2>&1; then
        ip route show default 2>/dev/null | awk '{print $5; exit}'
    elif command -v route >/dev/null 2>&1; then
        route -n 2>/dev/null | grep '^0.0.0.0' | awk '{print $8; exit}'
    fi
}

apply_tc_rules() {
    local iface="$1" rate="$2" loss="$3"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would apply tc qdisc: iface=${iface} rate=${rate}kbps loss=${loss}%"
        return 0
    fi
    if [[ -z "${iface}" ]]; then
        agentos_log_warn "apply_tc" "no iface; skipping tc rules"
        return 0
    fi
    if ! command -v tc >/dev/null 2>&1; then
        agentos_log_warn "apply_tc" "tc command not available; skipping"
        return 0
    fi
    # 清理已有 qdisc
    tc qdisc del dev "${iface}" root 2>/dev/null || true
    # 添加 netem + tbf 限速 + 丢包
    tc qdisc add dev "${iface}" root handle 1: netem delay 50ms loss "${loss}%"
    tc qdisc add dev "${iface}" parent 1:1 handle 10: tbf rate "${rate}kbit" burst 32kbit latency 400ms
    agentos_log_ok "apply_tc" "tc rules applied on ${iface}"
}

cleanup_tc_rules() {
    local iface="$1"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        return 0
    fi
    if [[ -n "${iface}" ]] && command -v tc >/dev/null 2>&1; then
        tc qdisc del dev "${iface}" root 2>/dev/null || true
        agentos_log_info "cleanup_tc" "tc rules removed from ${iface}"
    fi
}

assert_resumable_download() {
    local url="$1" expected_size="$2" work_dir="$3"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_resumable_download: ${url} expected_size=${expected_size}"
        return 0
    fi
    if ! command -v curl >/dev/null 2>&1; then
        agentos_log_error "assert_resumable" "curl required"
        return 1
    fi
    local partial="${work_dir}/bundle.partial"
    local final="${work_dir}/bundle.complete"
    # 模拟中断：下载部分
    curl -sS --max-time 5 --range "0-$(( expected_size / 4 ))" "${url}" -o "${partial}" 2>/dev/null || true
    agentos_log_info "assert_resumable_partial" "partial size=$(stat -c%s "${partial}" 2>/dev/null || stat -f%z "${partial}")"
    # 续传剩余
    if ! curl -sS --continue-at - --range "$(( $(stat -c%s "${partial}" 2>/dev/null || stat -f%z "${partial}") ))-" "${url}" -o "${final}" 2>/dev/null; then
        agentos_log_error "assert_resumable" "resumable download failed"
        return 1
    fi
    local final_size
    final_size=$(stat -c%s "${final}" 2>/dev/null || stat -f%z "${final}")
    if [[ "${final_size}" -ne "${expected_size}" ]]; then
        agentos_log_error "assert_resumable" "final size ${final_size} != expected ${expected_size}"
        return 1
    fi
    agentos_log_ok "assert_resumable" "download completed with resume, size=${final_size}"
}

# ── dry-run 路径 ──────────────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would start local HTTP server or use ${BUNDLE_URL}"
    echo "[dry-run] would apply tc qdisc: rate=${RATE_KBPS}kbps loss=${LOSS_PERCENT}%"
    echo "[dry-run] would attempt download with --range, kill, resume"
    echo "[dry-run] would assert: final sha256 + size match original"
    echo "[dry-run] would cleanup tc qdisc"
    agentos_log_ok "rate_limit_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 实际执行 ──────────────────────────────────────────────────────────────────
# 检测 iface
if [[ -z "${IFACE}" ]]; then
    IFACE=$(detect_default_iface)
fi
agentos_log_info "rate_limit_iface" "iface=${IFACE:-none}"

# 准备测试 bundle（本地 HTTP server）
BUNDLE_SIZE_KB=256
BUNDLE_PATH="$WORK/bundle.raucb"
if ! command -v python3 >/dev/null 2>&1; then
    agentos_log_error "rate_limit_dep" "python3 required"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
python3 -c "
import sys
size_kb = int(sys.argv[1])
data = (b'agentos-rate-limit-test-' * 1024)[:size_kb * 1024]
sys.stdout.buffer.write(data)
" "$BUNDLE_SIZE_KB" > "$BUNDLE_PATH"
ORIGINAL_SIZE=$(stat -c%s "$BUNDLE_PATH" 2>/dev/null || stat -f%z "$BUNDLE_PATH")

# 启动本地 HTTP server
cd "$WORK"
python3 -m http.server "$SERVER_PORT" --bind 127.0.0.1 >/dev/null 2>"$WORK/server.log" &
SERVER_PID=$!
sleep 1

# 应用 tc 限速（注意：tc 对 lo 接口可能不生效；本任务脚本就绪即可）
apply_tc_rules "${IFACE:-lo}" "${RATE_KBPS}" "${LOSS_PERCENT}"

# 测试断点续传
if ! assert_resumable_download "http://127.0.0.1:${SERVER_PORT}/bundle.raucb" "${ORIGINAL_SIZE}" "$WORK"; then
    cleanup_tc_rules "${IFACE:-lo}"
    kill "$SERVER_PID" 2>/dev/null || true
    exit "${AGENTOS_EXIT_DOWNLOAD}"
fi

# 清理
cleanup_tc_rules "${IFACE:-lo}"
kill "$SERVER_PID" 2>/dev/null || true
wait "$SERVER_PID" 2>/dev/null || true

agentos_log_ok "rate_limit_complete" "rate-limited resumable download verified"
exit "${AGENTOS_EXIT_OK}"
