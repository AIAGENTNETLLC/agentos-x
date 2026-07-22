#!/usr/bin/env bash
# AgentOS X — Hardware Test: 驱动门禁
# SubTask 20.5: 断言 manifest required_modules 全部 lsmod 加载
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-hw-driver-$$"
MANIFEST="${AGENTOS_DRIVER_MANIFEST:-}"

usage() {
    cat >&2 <<USAGE
Usage: test-driver-gate.sh [--manifest <driver-manifest.json>] [--dry-run]

Optional:
  --manifest   JSON manifest with required_modules array
               (schema: { "required_modules": ["i915", "nvme", ...] })
  --dry-run    print steps without checking
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --manifest)  MANIFEST="$2"; shift 2;;
        --dry-run)   DRY_RUN=1; shift;;
        --work-dir)  WORK="$2"; shift 2;;
        -h|--help)   usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "hw_drv_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

mkdir -p "$WORK"
agentos_log_info "hw_drv_start" "manifest=${MANIFEST:-none} dry_run=${DRY_RUN}"

# ── 断言函数 ──────────────────────────────────────────────────────────────────
assert_module_loaded() {
    local module="$1"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_module_loaded: ${module}"
        return 0
    fi
    if lsmod 2>/dev/null | awk '{print $1}' | grep -qx "${module}"; then
        agentos_log_ok "assert_module" "${module} loaded"
        return 0
    fi
    # 尝试 modprobe -n dry-run 看是否可加载
    if command -v modprobe >/dev/null 2>&1; then
        if modprobe -n "${module}" 2>/dev/null; then
            agentos_log_warn "assert_module" "${module} not loaded but available via modprobe"
            return 1
        fi
    fi
    agentos_log_error "assert_module" "${module} not loaded and not available"
    return 1
}

# ── dry-run 路径 ──────────────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would read manifest required_modules array"
    echo "[dry-run] would assert each module is loaded via lsmod"
    echo "[dry-run] would fallback to modprobe -n <module> dry-run check"
    if [[ -n "${MANIFEST}" && -f "${MANIFEST}" ]]; then
        echo "[dry-run] manifest:"
        cat "${MANIFEST}" 2>/dev/null | head -20
    fi
    agentos_log_ok "hw_drv_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 实际执行 ──────────────────────────────────────────────────────────────────
REQUIRED_MODULES=()
if [[ -n "${MANIFEST}" && -f "${MANIFEST}" ]]; then
    if command -v jq >/dev/null 2>&1; then
        while IFS= read -r mod; do
            [[ -n "${mod}" && "${mod}" != "null" ]] && REQUIRED_MODULES+=("${mod}")
        done < <(jq -r '.required_modules[]?' "${MANIFEST}" 2>/dev/null || true)
    else
        agentos_log_warn "hw_drv_jq" "jq not available; cannot parse manifest"
    fi
fi

if [[ ${#REQUIRED_MODULES[@]} -eq 0 ]]; then
    # 无 manifest 时检查常见必需模块（best-effort）
    REQUIRED_MODULES=("nvme" "ext4" "btrfs" "dm_mod")
    agentos_log_warn "hw_drv_no_manifest" \
        "no manifest provided; checking common modules: ${REQUIRED_MODULES[*]}"
fi

FAIL_COUNT=0
for mod in "${REQUIRED_MODULES[@]}"; do
    if ! assert_module_loaded "${mod}"; then
        FAIL_COUNT=$((FAIL_COUNT + 1))
    fi
done

if [[ ${FAIL_COUNT} -gt 0 ]]; then
    agentos_log_error "hw_drv_complete" "${FAIL_COUNT} required module(s) not loaded"
    exit "${AGENTOS_EXIT_HARDWARE}"
fi

agentos_log_ok "hw_drv_complete" "all ${#REQUIRED_MODULES[@]} required modules loaded"
exit "${AGENTOS_EXIT_OK}"
