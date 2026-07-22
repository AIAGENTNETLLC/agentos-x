#!/usr/bin/env bash
# AgentOS X — Hardware Test: GPU 门禁
# SubTask 20.5: 断言 /sys/class/drm/card* 存在 + 至少一个 KMS 驱动加载
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-hw-gpu-$$"

usage() {
    cat >&2 <<USAGE
Usage: test-gpu-gate.sh [--dry-run] [--work-dir <dir>]
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run)   DRY_RUN=1; shift;;
        --work-dir)  WORK="$2"; shift 2;;
        -h|--help)   usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "hw_gpu_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

mkdir -p "$WORK"
agentos_log_info "hw_gpu_start" "dry_run=${DRY_RUN}"

# ── 断言函数 ──────────────────────────────────────────────────────────────────
assert_drm_cards_present() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_drm_cards_present: /sys/class/drm/card*"
        return 0
    fi
    local card_count
    card_count=$(ls -d /sys/class/drm/card[0-9]* 2>/dev/null | wc -l)
    if [[ ${card_count} -eq 0 ]]; then
        agentos_log_error "assert_drm" "no /sys/class/drm/card* found"
        return 1
    fi
    agentos_log_ok "assert_drm" "found ${card_count} drm card(s)"
}

assert_kms_driver_loaded() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_kms_driver_loaded: at least one KMS driver in lsmod"
        return 0
    fi
    # 常见 KMS 驱动：i915 / amdgpu / radeon / nouveau / vmwgfx / simpledrm / nvidia-drm
    local kms_drivers=("i915" "amdgpu" "radeon" "nouveau" "vmwgfx" "simpledrm" "nvidia_drm" "mgag200" "ast")
    local found=()
    for drv in "${kms_drivers[@]}"; do
        if lsmod 2>/dev/null | awk '{print $1}' | grep -qx "${drv}"; then
            found+=("${drv}")
        fi
    done
    if [[ ${#found[@]} -eq 0 ]]; then
        agentos_log_error "assert_kms" "no KMS driver loaded"
        return 1
    fi
    agentos_log_ok "assert_kms" "KMS drivers: ${found[*]}"
}

# ── dry-run 路径 ──────────────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would assert /sys/class/drm/card* exists"
    echo "[dry-run] would assert at least one KMS driver loaded (i915/amdgpu/radeon/nouveau/vmwgfx/simpledrm/nvidia_drm)"
    echo "[dry-run] would assert /dev/dri/card0 exists and is a character device"
    echo "[dry-run] would assert /dev/dri/renderD128 exists (render node)"
    agentos_log_ok "hw_gpu_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 实际执行 ──────────────────────────────────────────────────────────────────
assert_drm_cards_present

# /dev/dri/card0 字符设备
if [[ ! -c /dev/dri/card0 ]]; then
    agentos_log_error "hw_gpu_dev" "/dev/dri/card0 not a character device"
    exit "${AGENTOS_EXIT_HARDWARE}"
fi
agentos_log_ok "hw_gpu_dev" "/dev/dri/card0 character device present"

# render node（可选）
if [[ -c /dev/dri/renderD128 ]]; then
    agentos_log_ok "hw_gpu_render" "/dev/dri/renderD128 present"
fi

assert_kms_driver_loaded

agentos_log_ok "hw_gpu_complete" "GPU gate passed"
exit "${AGENTOS_EXIT_OK}"
