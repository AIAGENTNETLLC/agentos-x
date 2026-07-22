#!/usr/bin/env bash
# AgentOS X — Legacy 单槽设备迁移 preflight（shell 池脚本）
#
# Task 18.1: 在 legacy 单 rootfs 设备上执行迁移前检查。验证当前是 legacy 单槽
# 布局、当前 AgentOS 版本、磁盘容量满足新 A/B 布局最小要求、外部备份目标可写、
# 设备身份/证书/密钥存在、PG 数据存在、AGPK 列表可枚举。
#
# 输出：<backup-target>/preflight-report.json
# 退出码：0 通过 / 非 0 失败（AGENTOS_EXIT_*）
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/分区大小，均通过参数或 edition profile JSON 注入
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#
# 用法：
#   preflight-legacy.sh --backup-target <path> [--edition-profile <profile.json>] \
#     [--min-disk-gb <N>]
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

agentos_assert_strict_mode

# ── 参数解析 ─────────────────────────────────────────────────────────────────
BACKUP_TARGET="${AGENTOS_BACKUP_TARGET:-/mnt/backup}"
EDITION_PROFILE=""
MIN_DISK_GB_OVERRIDE=""

usage() {
    cat >&2 <<USAGE
Usage: preflight-legacy.sh --backup-target <path> \\
  [--edition-profile <profile.json>] [--min-disk-gb <N>]

Required:
  --backup-target    writable directory for preflight report and backups

Optional:
  --edition-profile  target edition profile JSON (source of min_disk_gb for new A/B layout)
  --min-disk-gb      override minimum disk capacity in GiB (alternative to --edition-profile)
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --backup-target)   BACKUP_TARGET="$2"; shift 2;;
        --edition-profile) EDITION_PROFILE="$2"; shift 2;;
        --min-disk-gb)     MIN_DISK_GB_OVERRIDE="$2"; shift 2;;
        -h|--help)         usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "preflight_legacy_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

die() {
    agentos_log_error "preflight_legacy" "$*"
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

[[ -n "${BACKUP_TARGET}" ]] || die "--backup-target required"

# ── 解析 min_disk_gb（不硬编码；从 profile / override 读取）─────────────────
MIN_DISK_GB=""
if [[ -n "${EDITION_PROFILE}" ]]; then
    [[ -f "${EDITION_PROFILE}" ]] || die "edition profile not found: ${EDITION_PROFILE}"
    MIN_DISK_GB="$(agentos_profile_get "${EDITION_PROFILE}" '.min_disk_gb')"
fi
if [[ -n "${MIN_DISK_GB_OVERRIDE}" ]]; then
    MIN_DISK_GB="${MIN_DISK_GB_OVERRIDE}"
fi

mkdir -p "${BACKUP_TARGET}"

agentos_log_info "preflight_legacy_start" \
    "backup_target=${BACKUP_TARGET} edition_profile=${EDITION_PROFILE:-none} min_disk_gb=${MIN_DISK_GB:-none}"

# ── 1. 当前是否为 legacy 单槽布局 ───────────────────────────────────────────
# 读 /proc/mounts 确认 / 挂载自单一 root 分区；lsblk 确认无 rootfs_b 标志
detect_layout() {
    local root_src; root_src="$(awk '$2=="/" {print $1; exit}' /proc/mounts 2>/dev/null || true)"
    # 检查是否存在 rootfs_b 分区标签（A/B 布局标志）
    if lsblk -o PARTLABEL -n 2>/dev/null | grep -qi "agentos-root-b"; then
        echo "ab"
    elif lsblk -o NAME,PARTLABEL -n 2>/dev/null | grep -qi "rootfs_b"; then
        echo "ab"
    else
        echo "legacy"
    fi
    echo "${root_src}" >&2
}

LAYOUT_INFO="$(detect_layout 2>/tmp/agentos-preflight-rootsrc)"
LAYOUT_TYPE="${LAYOUT_INFO}"
ROOT_SRC="$(cat /tmp/agentos-preflight-rootsrc 2>/dev/null || true)"
rm -f /tmp/agentos-preflight-rootsrc

if [[ "${LAYOUT_TYPE}" != "legacy" ]]; then
    agentos_log_error "preflight_legacy_layout" \
        "expected legacy single-slot layout, detected ${LAYOUT_TYPE} (root_src=${ROOT_SRC})"
    LAYOUT_PASS="false"
else
    agentos_log_ok "preflight_legacy_layout" "legacy single-slot confirmed (root_src=${ROOT_SRC})"
    LAYOUT_PASS="true"
fi

# ── 2. 当前 AgentOS 版本（/etc/os-release VERSION_ID）─────────────────────
CURRENT_VERSION=""
if [[ -f /etc/os-release ]]; then
    CURRENT_VERSION="$(. /etc/os-release 2>/dev/null && echo "${VERSION_ID:-}" || true)"
fi
if [[ -z "${CURRENT_VERSION}" ]]; then
    agentos_log_warn "preflight_legacy_version" "could not read VERSION_ID from /etc/os-release"
else
    agentos_log_ok "preflight_legacy_version" "current=${CURRENT_VERSION}"
fi
VERSION_PASS=$([[ -n "${CURRENT_VERSION}" ]] && echo "true" || echo "false")

# ── 3. 磁盘总容量是否满足新 A/B 布局最小要求 ────────────────────────────────
# 推断当前系统所在磁盘
detect_root_disk() {
    local src="${1:-}"
    [[ -n "${src}" ]] || return 0
    # 解析 root_src → 顶层块设备（如 /dev/sda3 → /dev/sda；/dev/nvme0n1p3 → /dev/nvme0n1）
    local base
    case "${src}" in
        /dev/mapper/*|/dev/dm-*)
            # LVM/dm，回退到 lsblk PKNAME
            lsblk -ndo PKNAME "${src}" 2>/dev/null | head -1 | sed 's|^|/dev/|'
            return 0
            ;;
        /dev/nvme*|/dev/mmcblk*)
            base="$(echo "${src}" | sed -E 's/p[0-9]+$//')"
            ;;
        /dev/sd*|/dev/vd*|/dev/xvd*|/dev/hd*)
            base="$(echo "${src}" | sed -E 's/[0-9]+$//')"
            ;;
        *)
            lsblk -ndo PKNAME "${src}" 2>/dev/null | head -1 | sed 's|^|/dev/|'
            return 0
            ;;
    esac
    [[ -n "${base}" ]] && echo "${base}"
}

ROOT_DISK="$(detect_root_disk "${ROOT_SRC}")"
CAPACITY_PASS="false"
CAPACITY_ACTUAL_BYTES=0
CAPACITY_REQUIRED_BYTES=0
if [[ -n "${MIN_DISK_GB}" && -n "${ROOT_DISK}" && -b "${ROOT_DISK}" ]]; then
    CAPACITY_REQUIRED_BYTES=$(( MIN_DISK_GB * 1024 * 1024 * 1024 ))
    if agentos_check_min_capacity "${ROOT_DISK}" "${CAPACITY_REQUIRED_BYTES}" >/dev/null 2>&1; then
        CAPACITY_PASS="true"
        CAPACITY_ACTUAL_BYTES="$(blockdev --getsize64 "${ROOT_DISK}" 2>/dev/null || echo 0)"
        agentos_log_ok "preflight_legacy_capacity" \
            "disk=${ROOT_DISK} actual=${CAPACITY_ACTUAL_BYTES} required=${CAPACITY_REQUIRED_BYTES}"
    else
        CAPACITY_ACTUAL_BYTES="$(blockdev --getsize64 "${ROOT_DISK}" 2>/dev/null || echo 0)"
        agentos_log_error "preflight_legacy_capacity" \
            "disk=${ROOT_DISK} actual=${CAPACITY_ACTUAL_BYTES} required=${CAPACITY_REQUIRED_BYTES}"
    fi
elif [[ -z "${MIN_DISK_GB}" ]]; then
    agentos_log_warn "preflight_legacy_capacity" \
        "min_disk_gb not provided (pass --edition-profile or --min-disk-gb); skipping capacity check"
    CAPACITY_PASS="skipped"
else
    agentos_log_error "preflight_legacy_capacity" \
        "cannot determine root disk from root_src=${ROOT_SRC}; disk=${ROOT_DISK:-none}"
fi

# ── 4. 外部备份目标可写性与空间 ───────────────────────────────────────────────
BACKUP_PASS="false"
BACKUP_FREE_BYTES=0
if [[ -d "${BACKUP_TARGET}" ]] && [[ -w "${BACKUP_TARGET}" ]]; then
    BACKUP_FREE_BYTES="$(df -P --output=avail "${BACKUP_TARGET}" 2>/dev/null | tail -1 | tr -d ' ' || echo 0)"
    # 最小要求 1 GiB 可写空间（pre-flight 报告 + manifest 占用很小）
    BACKUP_MIN_BYTES=$(( 1 * 1024 * 1024 * 1024 ))
    if (( BACKUP_FREE_BYTES >= BACKUP_MIN_BYTES )); then
        BACKUP_PASS="true"
        agentos_log_ok "preflight_legacy_backup" \
            "target=${BACKUP_TARGET} free=${BACKUP_FREE_BYTES} bytes (writable)"
    else
        agentos_log_error "preflight_legacy_backup" \
            "target=${BACKUP_TARGET} free=${BACKUP_FREE_BYTES} bytes (insufficient, need >= ${BACKUP_MIN_BYTES})"
    fi
else
    agentos_log_error "preflight_legacy_backup" \
        "target=${BACKUP_TARGET} not writable or not a directory"
fi

# ── 5. 设备身份/证书/密钥存在性 ───────────────────────────────────────────────
IDENTITY_PATHS=(
    /etc/agentos/identity.json
    /etc/agentos/certs
)
IDENTITY_FOUND=()
for p in "${IDENTITY_PATHS[@]}"; do
    if [[ -e "${p}" ]]; then
        IDENTITY_FOUND+=("${p}")
    fi
done
IDENTITY_PASS=$([[ ${#IDENTITY_FOUND[@]} -gt 0 ]] && echo "true" || echo "false")
if [[ "${IDENTITY_PASS}" == "true" ]]; then
    agentos_log_ok "preflight_legacy_identity" "found: ${IDENTITY_FOUND[*]}"
else
    agentos_log_error "preflight_legacy_identity" "no identity/cert found under /etc/agentos/"
fi

# ── 6. PG 数据存在性（home/data/pgvector-db/）────────────────────────────────
PG_DATA_CANDIDATES=(
    /home/data/pgvector-db
    /home/agentx/data/pgvector-db
    /data/@postgres
)
PG_DATA_PATH=""
for p in "${PG_DATA_CANDIDATES[@]}"; do
    if [[ -d "${p}" ]]; then
        PG_DATA_PATH="${p}"
        break
    fi
done
PG_PASS=$([[ -n "${PG_DATA_PATH}" ]] && echo "true" || echo "false")
if [[ "${PG_PASS}" == "true" ]]; then
    agentos_log_ok "preflight_legacy_pg" "pg_data=${PG_DATA_PATH}"
else
    agentos_log_warn "preflight_legacy_pg" "no pgvector-db directory found (PG backup will be skipped if --include-pg=true)"
fi

# ── 7. AGPK 列表可枚举 ───────────────────────────────────────────────────────
AGPK_LIST=""
AGPK_COUNT=0
AGPK_DIR_CANDIDATES=(/data/@agpk /opt/agentos/agpk /var/lib/agentos/agpk)
AGPK_DIR=""
for p in "${AGPK_DIR_CANDIDATES[@]}"; do
    if [[ -d "${p}" ]]; then
        AGPK_DIR="${p}"
        break
    fi
done
if [[ -n "${AGPK_DIR}" ]]; then
    AGPK_LIST="$(ls -1 "${AGPK_DIR}" 2>/dev/null || true)"
    AGPK_COUNT=$(echo "${AGPK_LIST}" | grep -c . 2>/dev/null || echo 0)
    agentos_log_ok "preflight_legacy_agpk" "dir=${AGPK_DIR} count=${AGPK_COUNT}"
elif command -v agentx >/dev/null 2>&1; then
    if AGPK_LIST="$(agentx agpk list 2>/dev/null || true)"; then
        AGPK_COUNT=$(echo "${AGPK_LIST}" | grep -c . 2>/dev/null || echo 0)
        agentos_log_ok "preflight_legacy_agpk" "via agentx agpk list; count=${AGPK_COUNT}"
    else
        agentos_log_warn "preflight_legacy_agpk" "agentx agpk list failed"
    fi
else
    agentos_log_warn "preflight_legacy_agpk" "no AGPK directory or agentx CLI; cannot enumerate"
fi
AGPK_PASS="true"
if [[ -z "${AGPK_LIST}" && -z "${AGPK_DIR}" ]] && ! command -v agentx >/dev/null 2>&1; then
    AGPK_PASS="false"
fi

# ── 汇总 ─────────────────────────────────────────────────────────────────────
OVERALL_PASS="true"
for v in "${LAYOUT_PASS}" "${VERSION_PASS}" "${CAPACITY_PASS}" "${BACKUP_PASS}" \
         "${IDENTITY_PASS}" "${AGPK_PASS}"; do
    if [[ "${v}" != "true" && "${v}" != "skipped" ]]; then
        OVERALL_PASS="false"
        break
    fi
done

REPORT_PATH="${BACKUP_TARGET}/preflight-report.json"
python3 - "${REPORT_PATH}" \
    "${LAYOUT_TYPE}" "${LAYOUT_PASS}" "${ROOT_SRC:-}" "${ROOT_DISK:-}" \
    "${CURRENT_VERSION:-}" "${VERSION_PASS}" \
    "${MIN_DISK_GB:-}" "${CAPACITY_REQUIRED_BYTES}" "${CAPACITY_ACTUAL_BYTES}" "${CAPACITY_PASS}" \
    "${BACKUP_TARGET}" "${BACKUP_FREE_BYTES}" "${BACKUP_PASS}" \
    "${IDENTITY_FOUND[*]}" "${IDENTITY_PASS}" \
    "${PG_DATA_PATH:-}" "${PG_PASS}" \
    "${AGPK_DIR:-}" "${AGPK_COUNT}" "${AGPK_PASS}" \
    "${OVERALL_PASS}" <<'PY'
import json, sys, datetime
(out, layout, layout_pass, root_src, root_disk,
 ver, ver_pass,
 min_gb, req_bytes, act_bytes, cap_pass,
 bt, bt_free, bt_pass,
 id_found, id_pass,
 pg_path, pg_pass,
 agpk_dir, agpk_count, agpk_pass,
 overall) = sys.argv[1:]
doc = {
    "schema": "agentos.legacy_preflight_report/v1",
    "generated_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "overall_pass": overall == "true",
    "checks": {
        "layout": {
            "detected": layout,
            "expected": "legacy",
            "pass": layout_pass,
            "root_source": root_src or None,
            "root_disk": root_disk or None,
        },
        "version": {
            "current_version_id": ver or None,
            "pass": ver_pass == "true",
        },
        "capacity": {
            "min_disk_gb": int(min_gb) if min_gb else None,
            "required_bytes": int(req_bytes) if req_bytes else 0,
            "actual_bytes": int(act_bytes) if act_bytes else 0,
            "pass": cap_pass,
        },
        "backup_target": {
            "path": bt,
            "free_bytes": int(bt_free) if bt_free else 0,
            "pass": bt_pass == "true",
        },
        "identity": {
            "found_paths": id_found.split() if id_found else [],
            "pass": id_pass == "true",
        },
        "pg_data": {
            "path": pg_path or None,
            "pass": pg_pass == "true" if pg_pass != "skipped" else "skipped",
        },
        "agpk": {
            "dir": agpk_dir or None,
            "count": int(agpk_count) if agpk_count else 0,
            "pass": agpk_pass == "true",
        },
    },
}
with open(out, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False, sort_keys=True)
    f.write("\n")
print(f"OK: wrote {out}")
PY

if [[ "${OVERALL_PASS}" == "true" ]]; then
    agentos_log_ok "preflight_legacy_complete" "overall=pass report=${REPORT_PATH}"
    exit "${AGENTOS_EXIT_OK}"
else
    agentos_log_error "preflight_legacy_complete" "overall=fail report=${REPORT_PATH}"
    # preflight 失败映射到 ETC_DRIFT 之外用一个通用失败码；用 UNKNOWN 表达"preflight 不通过"
    # 但更精确：layout/capacity/backup 不通过应分别映射。这里统一用 UNKNOWN（1）。
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
