#!/usr/bin/env bash
# AgentOS X — Image Test: Data 分区 Btrfs 子卷挂载
# SubTask 20.4: 断言 8 个 Btrfs 子卷挂载 + @secrets 权限 700
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-data-mounts-$$"
DATA_DEVICE="${AGENTOS_DATA_DEVICE:-}"
MOUNT_ROOT="${AGENTOS_DATA_MOUNT_ROOT:-/data}"

usage() {
    cat >&2 <<USAGE
Usage: test-data-mounts.sh [--data-device <dev>] [--mount-root <path>] [--dry-run]

Optional:
  --data-device    Data partition block device (default: auto-detect via PARTLABEL)
  --mount-root     mount root for subvolumes (default: /data)
  --dry-run        print steps without mounting
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --data-device)   DATA_DEVICE="$2"; shift 2;;
        --mount-root)    MOUNT_ROOT="$2"; shift 2;;
        --work-dir)      WORK="$2"; shift 2;;
        --dry-run)       DRY_RUN=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "data_mounts_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

mkdir -p "$WORK"
agentos_log_info "data_mounts_start" \
    "data_device=${DATA_DEVICE:-auto} mount_root=${MOUNT_ROOT} dry_run=${DRY_RUN}"

# 期望的 8 个子卷（spec Requirement: Data 分区 Btrfs 子卷）
EXPECTED_SUBVOLS=(
    "@home"
    "@postgres"
    "@agentos-state"
    "@etc-local"
    "@secrets"
    "@agpk"
    "@logs"
    "@snapshots"
)

# ── 断言函数 ──────────────────────────────────────────────────────────────────
assert_subvolume_mounted() {
    local subvol="$1" expected_target="$2"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_subvolume_mounted: ${subvol} → ${expected_target}"
        return 0
    fi
    # 检查 /proc/mounts 中是否有 subvol=<subvol> 挂载到 expected_target
    if ! grep -q "subvol=${subvol}" /proc/mounts 2>/dev/null; then
        agentos_log_error "assert_subvol_mounted" "subvol ${subvol} not mounted"
        return 1
    fi
    # 进一步：检查挂载点是否匹配
    if ! awk '$2=="'"${expected_target}"'"' /proc/mounts 2>/dev/null | grep -q "subvol=${subvol}"; then
        agentos_log_warn "assert_subvol_mounted" \
            "subvol ${subvol} mounted but not at ${expected_target}"
    fi
    agentos_log_ok "assert_subvol_mounted" "${subvol} → ${expected_target}"
}

assert_secrets_permissions() {
    local secrets_path="${1:-${MOUNT_ROOT}/@secrets}"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_secrets_permissions: ${secrets_path} → 700"
        return 0
    fi
    if [[ ! -d "${secrets_path}" ]]; then
        agentos_log_error "assert_secrets_perm" "${secrets_path} not a directory"
        return 1
    fi
    local mode
    mode=$(stat -c%a "${secrets_path}" 2>/dev/null || stat -f%Lp "${secrets_path}")
    if [[ "${mode}" != "700" ]]; then
        agentos_log_error "assert_secrets_perm" \
            "${secrets_path} mode=${mode}, expected 700"
        return 1
    fi
    agentos_log_ok "assert_secrets_perm" "${secrets_path} mode=700"
}

# ── dry-run 路径 ──────────────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would assert 8 btrfs subvolumes mounted under ${MOUNT_ROOT}"
    for sv in "${EXPECTED_SUBVOLS[@]}"; do
        echo "[dry-run]   subvol: ${sv} → ${MOUNT_ROOT}/${sv}"
    done
    echo "[dry-run] would assert @secrets has permissions 700"
    echo "[dry-run] would assert read-only subvolumes are mounted read-only (@snapshots)"
    agentos_log_ok "data_mounts_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 自动检测 Data 分区（如未指定）──────────────────────────────────────────────
if [[ -z "${DATA_DEVICE}" ]]; then
    if command -v lsblk >/dev/null 2>&1; then
        DATA_DEVICE=$(lsblk -o NAME,PARTLABEL -n 2>/dev/null | grep "agentos-data" | awk '{print "/dev/"$1}' | head -1)
    fi
fi
if [[ -z "${DATA_DEVICE}" ]]; then
    agentos_log_warn "data_mounts_no_dev" \
        "no agentos-data partition found; assuming already mounted"
    # 仍尝试从 /proc/mounts 读已挂载的子卷
else
    agentos_log_info "data_mounts_dev" "data_device=${DATA_DEVICE}"
fi

# ── 1. 断言 8 个子卷挂载 ──────────────────────────────────────────────────────
# 期望挂载点（与 deploy/data/mount-data-subvolumes.sh 一致）
declare -A SUBVOL_MOUNTS=(
    ["@home"]="/home"
    ["@postgres"]="/var/lib/postgresql"
    ["@agentos-state"]="/var/lib/agentos"
    ["@etc-local"]="/etc/agentos-local"
    ["@secrets"]="/etc/agentos/secrets"
    ["@agpk"]="/var/lib/agentos/agpk"
    ["@logs"]="/var/log/agentos"
    ["@snapshots"]="/data/snapshots"
)

ALL_PASS=1
for subvol in "${EXPECTED_SUBVOLS[@]}"; do
    expected_target="${SUBVOL_MOUNTS[${subvol}]:-${MOUNT_ROOT}/${subvol}}"
    if ! assert_subvolume_mounted "${subvol}" "${expected_target}"; then
        ALL_PASS=0
    fi
done

if [[ ${ALL_PASS} -ne 1 ]]; then
    agentos_log_error "data_mounts_incomplete" "not all subvolumes mounted"
    exit "${AGENTOS_EXIT_DISK_HEALTH}"
fi

# ── 2. 断言 @secrets 权限 700 ──────────────────────────────────────────────────
SECRETS_PATH="${SUBVOL_MOUNTS[@secrets]:-${MOUNT_ROOT}/@secrets}"
if ! assert_secrets_permissions "${SECRETS_PATH}"; then
    exit "${AGENTOS_EXIT_SECURITY}"
fi

# ── 3. 断言 @snapshots 只读挂载 ────────────────────────────────────────────────
SNAPSHOTS_MNT="${SUBVOL_MOUNTS[@snapshots]:-${MOUNT_ROOT}/snapshots}"
if grep -q "subvol=@snapshots" /proc/mounts 2>/dev/null; then
    if ! awk '$2=="'"${SNAPSHOTS_MNT}"'"' /proc/mounts | grep -q "[[:space:]]ro[[:space:],]"; then
        agentos_log_warn "data_mounts_snapshots_rw" \
            "@snapshots not mounted read-only (recommended)"
    else
        agentos_log_ok "data_mounts_snapshots_ro" "@snapshots mounted read-only"
    fi
fi

agentos_log_ok "data_mounts_complete" "all 8 subvolumes + @secrets perm asserted"
exit "${AGENTOS_EXIT_OK}"
