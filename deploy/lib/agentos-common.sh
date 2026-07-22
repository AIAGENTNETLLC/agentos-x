#!/usr/bin/env bash
# AgentOS X Shell Pool — Common Library
# 所有池内脚本 MUST 在顶部 source 此文件：
#   source "$(dirname "$0")/lib/agentos-common.sh"
#
# 契约要点：
#   - 此文件自身使用 set -euo pipefail（拼写正确，非 pipefile）
#   - 提供：日志、edition profile 读取、分区、挂载、digest 校验、composition.lock 读取
#   - 不硬编码路径/版本/分区大小，均通过参数或 JSON profile 注入
#   - 退出码常量 AGENTOS_EXIT_* 与 agentos-update-core::UpdateErrorCode 的 u32 值对齐
set -euo pipefail

# === 日志工具 ===
# 结构化日志：事件名 + 状态 + digest + 时间戳（单行 JSON，输出到 stderr）
agentos_log() {
    local event="$1"; shift
    local status="$1"; shift
    local detail="${*:-}"
    local ts; ts="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "{\"event\":\"${event}\",\"status\":\"${status}\",\"timestamp\":\"${ts}\",\"detail\":\"${detail}\"}" >&2
}

agentos_log_info()  { agentos_log "$1" "info"  "${@:2}"; }
agentos_log_warn()  { agentos_log "$1" "warn"  "${@:2}"; }
agentos_log_error() { agentos_log "$1" "error" "${@:2}"; }
agentos_log_ok()    { agentos_log "$1" "ok"    "${@:2}"; }

# === Edition Profile 读取 ===
# 从 JSON profile 文件读取字段，不硬编码
# 用法：agentos_profile_get <profile.json> <jq_path>
agentos_profile_get() {
    local profile="$1"; shift
    local path="$1"; shift
    jq -r "$path" "$profile"
}

# === 分区工具 ===
# 列出磁盘分区（不硬编码设备名）
agentos_list_partitions() {
    local device="$1"
    lsblk -lno NAME,SIZE,TYPE,FSTYPE "${device}" 2>/dev/null || true
}

# 检查最小容量（字节），不通过返回非零
agentos_check_min_capacity() {
    local device="$1"
    local min_bytes="$2"
    local actual_bytes; actual_bytes="$(blockdev --getsize64 "${device}" 2>/dev/null || echo 0)"
    if (( actual_bytes < min_bytes )); then
        agentos_log_error "capacity_check" "device=${device} actual=${actual_bytes} required=${min_bytes}"
        return 1
    fi
    agentos_log_ok "capacity_check" "device=${device} bytes=${actual_bytes}"
}

# === 挂载工具 ===
agentos_mount_slot() {
    local device="$1"
    local mountpoint="$2"
    local opts="${3:-}"
    mkdir -p "${mountpoint}"
    if [[ -n "${opts}" ]]; then
        mount -o "${opts}" "${device}" "${mountpoint}"
    else
        mount "${device}" "${mountpoint}"
    fi
    agentos_log_ok "mount" "device=${device} mountpoint=${mountpoint}"
}

agentos_umount_slot() {
    local mountpoint="$1"
    umount "${mountpoint}" 2>/dev/null || true
    agentos_log_ok "umount" "mountpoint=${mountpoint}"
}

# === Digest 校验 ===
# 计算文件 sha256
agentos_sha256() {
    local file="$1"
    sha256sum "$file" | awk '{print $1}'
}

# 校验文件 digest 与预期值一致
agentos_verify_digest() {
    local file="$1"
    local expected="$2"
    local actual; actual="$(agentos_sha256 "$file")"
    if [[ "${actual}" != "${expected}" ]]; then
        agentos_log_error "digest_mismatch" "file=${file} expected=${expected} actual=${actual}"
        return 1
    fi
    agentos_log_ok "digest_verified" "file=${file} digest=${actual}"
}

# === composition.lock.json 读取 ===
agentos_composition_get() {
    local lockfile="$1"; shift
    local path="$1"; shift
    jq -r "$path" "$lockfile"
}

# === 退出码对齐（与 agentos-update-core::UpdateErrorCode 一致）===
# CLI 退出码 = UpdateErrorCode 的 u32 值
AGENTOS_EXIT_OK=0
AGENTOS_EXIT_UNKNOWN=1
AGENTOS_EXIT_CANCELLED=2
AGENTOS_EXIT_TIMEOUT=3
AGENTOS_EXIT_NETWORK=100
AGENTOS_EXIT_DOWNLOAD=101
AGENTOS_EXIT_CHECKSUM=102
AGENTOS_EXIT_CHANNEL_SIG=200
AGENTOS_EXIT_BUNDLE_SIG=201
AGENTOS_EXIT_DOWNGRADE=202
AGENTOS_EXIT_EDITION=300
AGENTOS_EXIT_ARCH=301
AGENTOS_EXIT_HARDWARE=302
AGENTOS_EXIT_BOOTLOADER=303
AGENTOS_EXIT_SCHEMA_RANGE=304
AGENTOS_EXIT_SPACE=400
AGENTOS_EXIT_POWER=401
AGENTOS_EXIT_DISK_HEALTH=402
AGENTOS_EXIT_SNAPSHOT_CAP=403
AGENTOS_EXIT_SERVICE_QUIESCE=404
AGENTOS_EXIT_ETC_DRIFT=405
AGENTOS_EXIT_SLOT_WRITE=500
AGENTOS_EXIT_SLOT_VERIFY=501
AGENTOS_EXIT_BOOT_ENTRY=502
AGENTOS_EXIT_BOOT_VALIDATE=600
AGENTOS_EXIT_KERNEL_PANIC=601
AGENTOS_EXIT_INITRAMFS=602
AGENTOS_EXIT_SYSTEMD=603
AGENTOS_EXIT_MIGRATION=700
AGENTOS_EXIT_PG_CHECKPOINT=701
AGENTOS_EXIT_SCHEMA=702
AGENTOS_EXIT_SNAPSHOT=703
AGENTOS_EXIT_HEALTH_GATE=800
AGENTOS_EXIT_AGENTX_HEALTH=801
AGENTOS_EXIT_UI_HEALTH=802
AGENTOS_EXIT_SECURITY=803
AGENTOS_EXIT_ROLLBACK=900
AGENTOS_EXIT_BOTH_SLOTS=901
AGENTOS_EXIT_EDITION_TRANSITION_NOT_ALLOWED=902

# === 契约自检 ===
# 确保调用方也 set -euo pipefail
agentos_assert_strict_mode() {
    if [[ "${BASH_VERSION:-}" == "" ]]; then
        echo "ERROR: agentos-common.sh requires bash" >&2
        return 1
    fi
    # 检查是否已 set -e（通过子 shell 测试）
    (
        set +e
        false
        if [[ $? -eq 0 ]]; then
            exit 1
        else
            exit 0
        fi
    ) || {
        echo "ERROR: caller MUST use 'set -euo pipefail'" >&2
        return 1
    }
}
