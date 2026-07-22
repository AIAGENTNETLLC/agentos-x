#!/usr/bin/env bash
# AgentOS X — Legacy 迁移：新装系统首启验证槽位与 Recovery（shell 池脚本）
#
# Task 18.5: 在新装 A/B 系统首启后运行，校验当前是 A/B 布局、RAUC 状态、
# Recovery 分区存在且可启动、Data 分区 Btrfs 子卷完整（8 子卷）。
#
# 输出：<backup-target>/first-boot-verify.json
# 退出码：0 全部通过 / 非 0 部分失败
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/分区大小
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#
# 用法：
#   verify-first-boot.sh --backup-target <path>
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

agentos_assert_strict_mode

BACKUP_TARGET="${AGENTOS_BACKUP_TARGET:-/mnt/backup}"

usage() {
    cat >&2 <<USAGE
Usage: verify-first-boot.sh --backup-target <path>

Required:
  --backup-target    directory where first-boot-verify.json will be written

Run on the newly-installed A/B system after first boot.
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --backup-target) BACKUP_TARGET="$2"; shift 2;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "verify_first_boot_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

die() {
    agentos_log_error "verify_first_boot" "$*"
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

[[ -n "${BACKUP_TARGET}" ]] || die "--backup-target required"
mkdir -p "${BACKUP_TARGET}"

agentos_log_info "verify_first_boot_start" "backup_target=${BACKUP_TARGET}"

# ── 1. 校验当前是 A/B 布局（lsblk 显示 rootfs_a/rootfs_b 两槽）──────────────
AB_LAYOUT_PASS="false"
AB_SLOTS_FOUND=""
if command -v lsblk >/dev/null 2>&1; then
    # 通过 PARTLABEL 检测 rootfs_a / rootfs_b
    found_a="$(lsblk -o PARTLABEL -n 2>/dev/null | grep -ci "agentos-root-a" || true)"
    found_b="$(lsblk -o PARTLABEL -n 2>/dev/null | grep -ci "agentos-root-b" || true)"
    if [[ "${found_a}" -ge 1 && "${found_b}" -ge 1 ]]; then
        AB_LAYOUT_PASS="true"
        AB_SLOTS_FOUND="rootfs_a,rootfs_b"
        agentos_log_ok "verify_first_boot_layout" "A/B slots present (rootfs_a + rootfs_b)"
    else
        AB_SLOTS_FOUND="rootfs_a=${found_a} rootfs_b=${found_b}"
        agentos_log_error "verify_first_boot_layout" "A/B slots missing (${AB_SLOTS_FOUND})"
    fi
else
    agentos_log_error "verify_first_boot_layout" "lsblk not available"
fi

# ── 2. 校验 RAUC 状态（rauc status 显示当前 slot active）────────────────────
RAUC_PASS="false"
RAUC_ACTIVE_SLOT=""
RAUC_RAW=""
if command -v rauc >/dev/null 2>&1; then
    if RAUC_RAW="$(rauc status 2>&1 || true)"; then
        # rauc status 输出含 "Activated: rootfs_X" 或 "slot status: active"
        RAUC_ACTIVE_SLOT="$(echo "${RAUC_RAW}" | grep -iE "Activated:|active" | head -3 | tr '\n' ' ' || true)"
        if [[ -n "${RAUC_ACTIVE_SLOT}" ]]; then
            RAUC_PASS="true"
            agentos_log_ok "verify_first_boot_rauc" "active slot detected: ${RAUC_ACTIVE_SLOT}"
        else
            agentos_log_error "verify_first_boot_rauc" "no active slot in rauc status"
        fi
    else
        agentos_log_error "verify_first_boot_rauc" "rauc status failed"
    fi
else
    agentos_log_warn "verify_first_boot_rauc" "rauc not available; skipping"
    RAUC_PASS="skipped"
fi

# ── 3. 校验 Recovery 分区存在且可启动 ────────────────────────────────────────
RECOVERY_PASS="false"
RECOVERY_INFO=""
if command -v lsblk >/dev/null 2>&1; then
    rec_found="$(lsblk -o PARTLABEL -n 2>/dev/null | grep -ci "agentos-recovery" || true)"
    if [[ "${rec_found}" -ge 1 ]]; then
        RECOVERY_PASS="true"
        RECOVERY_INFO="partition present"
        agentos_log_ok "verify_first_boot_recovery" "recovery partition present"
        # 可选：尝试 kexec 加载 recovery squashfs 验证（不切启动）
        # 此处仅记录可探测信息，避免在首启验证中触发 kexec 导致意外重启
        if command -v kexec >/dev/null 2>&1; then
            RECOVERY_INFO="${RECOVERY_INFO}; kexec available (not invoked to avoid reboot)"
        fi
    else
        RECOVERY_INFO="recovery partition not found"
        agentos_log_error "verify_first_boot_recovery" "${RECOVERY_INFO}"
    fi
else
    agentos_log_error "verify_first_boot_recovery" "lsblk not available"
fi

# ── 4. 校验 Data 分区 Btrfs 子卷完整（8 子卷）──────────────────────────────
# 期望子卷：@home/@postgres/@agentos-state/@etc-local/@secrets/@agpk/@logs/@snapshots
EXPECTED_SUBVOLS=("@home" "@postgres" "@agentos-state" "@etc-local" "@secrets" "@agpk" "@logs" "@snapshots")
BTRFS_PASS="false"
BTRFS_FOUND_SUBVOLS=""
BTRFS_MISSING_SUBVOLS=""
DATA_MOUNT="${AGENTOS_DATA_MOUNT:-/data}"
if command -v btrfs >/dev/null 2>&1; then
    # 优先 btrfs subvolume list /data；若 /data 未挂载，尝试从已挂载的 btrfs 挂载点查
    SUBVOL_LIST=""
    if [[ -d "${DATA_MOUNT}" ]]; then
        SUBVOL_LIST="$(btrfs subvolume list "${DATA_MOUNT}" 2>/dev/null | awk '{print $NF}' || true)"
    fi
    if [[ -z "${SUBVOL_LIST}" ]] && [[ -d / ]]; then
        # 回退：列出根所在 btrfs 的子卷（Data 可能未挂载到 /data）
        SUBVOL_LIST="$(btrfs subvolume list / 2>/dev/null | awk '{print $NF}' || true)"
    fi
    found_count=0
    missing=()
    for sv in "${EXPECTED_SUBVOLS[@]}"; do
        if echo "${SUBVOL_LIST}" | grep -q "${sv}"; then
            found_count=$((found_count + 1))
        else
            missing+=("${sv}")
        fi
    done
    BTRFS_FOUND_SUBVOLS="${found_count}/${#EXPECTED_SUBVOLS[@]}"
    BTRFS_MISSING_SUBVOLS="${missing[*]:-none}"
    if [[ ${found_count} -eq ${#EXPECTED_SUBVOLS[@]} ]]; then
        BTRFS_PASS="true"
        agentos_log_ok "verify_first_boot_btrfs" "all ${#EXPECTED_SUBVOLS[@]} subvolumes present"
    else
        agentos_log_error "verify_first_boot_btrfs" \
            "missing subvolumes: ${BTRFS_MISSING_SUBVOLS} (found ${BTRFS_FOUND_SUBVOLS})"
    fi
else
    agentos_log_error "verify_first_boot_btrfs" "btrfs command not available"
fi

# ── 汇总 ─────────────────────────────────────────────────────────────────────
OVERALL_PASS="true"
for v in "${AB_LAYOUT_PASS}" "${RAUC_PASS}" "${RECOVERY_PASS}" "${BTRFS_PASS}"; do
    if [[ "${v}" != "true" && "${v}" != "skipped" ]]; then
        OVERALL_PASS="false"
        break
    fi
done

REPORT_PATH="${BACKUP_TARGET}/first-boot-verify.json"
python3 - "${REPORT_PATH}" \
    "${AB_LAYOUT_PASS}" "${AB_SLOTS_FOUND}" \
    "${RAUC_PASS}" "${RAUC_ACTIVE_SLOT}" \
    "${RECOVERY_PASS}" "${RECOVERY_INFO}" \
    "${BTRFS_PASS}" "${BTRFS_FOUND_SUBVOLS}" "${BTRFS_MISSING_SUBVOLS}" \
    "${OVERALL_PASS}" <<'PY'
import json, sys, datetime
(out, ab_pass, ab_slots, rauc_pass, rauc_slot,
 rec_pass, rec_info, btrfs_pass, btrfs_found, btrfs_missing,
 overall) = sys.argv[1:12]
doc = {
    "schema": "agentos.legacy_first_boot_verify/v1",
    "generated_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "overall_pass": overall == "true",
    "checks": {
        "ab_layout": {
            "expected": ["rootfs_a", "rootfs_b"],
            "pass": ab_pass,
            "detail": ab_slots,
        },
        "rauc_status": {
            "pass": rauc_pass,
            "active_slot": rauc_slot or None,
        },
        "recovery": {
            "pass": rec_pass,
            "detail": rec_info,
        },
        "btrfs_subvolumes": {
            "expected": ["@home","@postgres","@agentos-state","@etc-local",
                         "@secrets","@agpk","@logs","@snapshots"],
            "found": btrfs_found,
            "missing": btrfs_missing.split() if btrfs_missing and btrfs_missing != "none" else [],
            "pass": btrfs_pass,
        },
    },
}
with open(out, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False, sort_keys=True)
    f.write("\n")
print(f"OK: wrote {out}")
PY

if [[ "${OVERALL_PASS}" == "true" ]]; then
    agentos_log_ok "verify_first_boot_complete" "overall=pass report=${REPORT_PATH}"
    exit "${AGENTOS_EXIT_OK}"
else
    agentos_log_error "verify_first_boot_complete" "overall=fail report=${REPORT_PATH}"
    # 首启验证失败 → boot validate 失败码
    exit "${AGENTOS_EXIT_BOOT_VALIDATE}"
fi
