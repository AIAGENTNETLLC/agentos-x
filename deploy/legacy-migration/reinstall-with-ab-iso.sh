#!/usr/bin/env bash
# AgentOS X — Legacy 迁移：使用经批准的新 ISO 重装 A/B 布局（shell 池脚本）
#
# Task 18.4: 编排入口。**不自动重装**（spec 要求"经批准的新 ISO"，重装需人工触发）。
# 校验 ISO 是经批准的版本（读 ISO 内 composition.lock.json 的 source_sha 比对批准清单
# <backup-target>/approved-isos.json），打印重装步骤指引。
#
# --yes 模式下仍不自动写盘（防止误操作），但会校验 ISO 完整性并准备 import 脚本调用参数。
#
# 输出：<backup-target>/reinstall-plan.json
# 退出码：0 计划就绪 / 非 0 校验失败
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/分区大小
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#   - 默认 dry-run；--yes 也不写盘，仅校验 ISO + 准备 import 参数
#
# 用法：
#   reinstall-with-ab-iso.sh --iso-path <path> --backup-target <path> [--yes]
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

agentos_assert_strict_mode

ISO_PATH=""
BACKUP_TARGET="${AGENTOS_BACKUP_TARGET:-/mnt/backup}"
APPLY=0  # 默认 dry-run；--yes 仅校验 ISO + 准备参数，不写盘

usage() {
    cat >&2 <<USAGE
Usage: reinstall-with-ab-iso.sh --iso-path <path> --backup-target <path> [--yes]

Required:
  --iso-path        path to the approved AgentOS A/B ISO image
  --backup-target   directory containing approved-isos.json and where
                    reinstall-plan.json will be written

Optional:
  --yes             validate ISO integrity + prepare import args (still does NOT
                    write to disk; reinstall is a manual, human-triggered step)

NOTE: This script NEVER auto-writes the disk. It validates the ISO against the
approved list and prints the manual reinstall steps. Even with --yes, the
operator must perform the actual reinstall by booting the ISO.
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --iso-path)      ISO_PATH="$2"; shift 2;;
        --backup-target) BACKUP_TARGET="$2"; shift 2;;
        --yes)           APPLY=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "reinstall_ab_iso_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

die() {
    agentos_log_error "reinstall_ab_iso" "$*"
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

[[ -n "${ISO_PATH}" ]] || die "--iso-path required"
[[ -n "${BACKUP_TARGET}" ]] || die "--backup-target required"
[[ -f "${ISO_PATH}" ]] || die "ISO not found: ${ISO_PATH}"
mkdir -p "${BACKUP_TARGET}"

APPROVED_LIST="${BACKUP_TARGET}/approved-isos.json"

agentos_log_info "reinstall_ab_iso_start" \
    "iso=${ISO_PATH} backup_target=${BACKUP_TARGET} apply=${APPLY}"

# ── 1. 计算 ISO sha256（完整性）──────────────────────────────────────────────
ISO_SHA256="$(agentos_sha256 "${ISO_PATH}")"
ISO_SIZE="$(stat -c '%s' "${ISO_PATH}" 2>/dev/null || stat -f '%z' "${ISO_PATH}" 2>/dev/null || echo 0)"
agentos_log_ok "reinstall_ab_iso_integrity" "sha256=${ISO_SHA256} size=${ISO_SIZE}"

# ── 2. 读 ISO 内 composition.lock.json 的 source_sha ────────────────────────
# 尝试 loopback mount ISO（read-only）读 composition.lock.json
# dry-run 不强制 root；若 mount 失败，回退到批准清单按 sha256 匹配
ISO_SOURCE_SHA=""
ISO_COMPOSITION_OK="false"
MOUNT_POINT="$(mktemp -d -t agentos-iso.XXXXXX)"
cleanup_mount() {
    if [[ -n "${MOUNT_POINT}" && -d "${MOUNT_POINT}" ]]; then
        umount "${MOUNT_POINT}" 2>/dev/null || true
        rmdir "${MOUNT_POINT}" 2>/dev/null || true
    fi
}
trap cleanup_mount EXIT

if command -v mount >/dev/null 2>&1 && [[ $EUID -eq 0 || "${APPLY}" -eq 1 ]]; then
    if mount -o loop,ro "${ISO_PATH}" "${MOUNT_POINT}" 2>/dev/null; then
        # 探测 composition.lock.json 路径
        LOCK_FILE=""
        for cand in \
            "${MOUNT_POINT}/composition.lock.json" \
            "${MOUNT_POINT}/.agentos/composition.lock.json" \
            "${MOUNT_POINT}/casper/composition.lock.json" \
            "${MOUNT_POINT}/live/composition.lock.json"
        do
            if [[ -f "${cand}" ]]; then LOCK_FILE="${cand}"; break; fi
        done
        if [[ -n "${LOCK_FILE}" ]]; then
            ISO_SOURCE_SHA="$(jq -r '.source_sha // empty' "${LOCK_FILE}" 2>/dev/null || true)"
            ISO_VERSION="$(jq -r '.version // empty' "${LOCK_FILE}" 2>/dev/null || true)"
            ISO_OTA_VER="$(jq -r '.ota_version // empty' "${LOCK_FILE}" 2>/dev/null || true)"
            ISO_EDITION="$(jq -r '.edition // empty' "${LOCK_FILE}" 2>/dev/null || true)"
            ISO_COMPOSITION_OK="true"
            agentos_log_ok "reinstall_ab_iso_composition" \
                "source_sha=${ISO_SOURCE_SHA} version=${ISO_VERSION:-?} edition=${ISO_EDITION:-?}"
        else
            agentos_log_warn "reinstall_ab_iso_composition" \
                "composition.lock.json not found in ISO; will match by sha256 only"
        fi
        cleanup_mount
    else
        agentos_log_warn "reinstall_ab_iso_mount" \
            "could not loop-mount ISO (need root); matching by sha256 only"
    fi
else
    agentos_log_warn "reinstall_ab_iso_mount" \
        "mount not available or not root; skipping composition.lock read (match by sha256)"
fi

# ── 3. 校验 ISO 在批准清单内 ────────────────────────────────────────────────
APPROVED="false"
APPROVAL_MATCH="none"
if [[ -f "${APPROVED_LIST}" ]]; then
    # 批准清单格式：{"approved":[{"source_sha":"...","sha256":"...","version":"..."},...]}
    if [[ -n "${ISO_SOURCE_SHA}" ]]; then
        if jq -e --arg sha "${ISO_SOURCE_SHA}" \
            '.approved | map(.source_sha) | index($sha)' \
            "${APPROVED_LIST}" >/dev/null 2>&1; then
            APPROVED="true"
            APPROVAL_MATCH="source_sha"
        fi
    fi
    if [[ "${APPROVED}" != "true" ]]; then
        if jq -e --arg sha "${ISO_SHA256}" \
            '.approved | map(.sha256) | index($sha)' \
            "${APPROVED_LIST}" >/dev/null 2>&1; then
            APPROVED="true"
            APPROVAL_MATCH="sha256"
        fi
    fi
else
    agentos_log_error "reinstall_ab_iso_approval" \
        "approved-isos.json not found: ${APPROVED_LIST}"
    die "missing approved-isos.json — cannot verify ISO approval"
fi

if [[ "${APPROVED}" != "true" ]]; then
    agentos_log_error "reinstall_ab_iso_approval" \
        "ISO not in approved list (iso_sha256=${ISO_SHA256} source_sha=${ISO_SOURCE_SHA:-none})"
    PLAN_PATH="${BACKUP_TARGET}/reinstall-plan.json"
    python3 - "${PLAN_PATH}" "${ISO_PATH}" "${ISO_SHA256}" "${ISO_SOURCE_SHA:-}" \
        "${APPROVED}" "${APPROVAL_MATCH}" "${APPLY}" <<'PY'
import json, sys, datetime
(out, iso, sha, ssha, approved, match, apply) = sys.argv[1:8]
doc = {
    "schema": "agentos.legacy_reinstall_plan/v1",
    "generated_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "iso_path": iso, "iso_sha256": sha, "iso_source_sha": ssha or None,
    "approved": approved == "true", "approval_match": match,
    "apply": apply == "1", "auto_write": False,
    "error": "ISO not in approved-isos.json",
}
with open(out, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False, sort_keys=True)
    f.write("\n")
PY
    exit "${AGENTOS_EXIT_CHANNEL_SIG}"
fi
agentos_log_ok "reinstall_ab_iso_approved" "match=${APPROVAL_MATCH}"

# ── 4. 打印重装步骤指引（不自动执行）──────────────────────────────────────────
INSTALLER_PATH="$(dirname "$0")/../desktop-image/install-to-disk-ab.sh"
IMPORTER_PATH="$(dirname "$0")/import-supported-data.sh"
EDITION_PROFILE_PATH="$(dirname "$0")/../desktop-image/edition-profile-desktop.json"

cat >&2 <<STEPS

==========================================================================
 AgentOS X Legacy → A/B 一次性迁移重装步骤（人工执行）
==========================================================================
本脚本不会自动写盘。请按以下步骤手动完成重装：

  步骤 1：从经批准的 ISO 启动
    - ISO:        ${ISO_PATH}
    - sha256:     ${ISO_SHA256}
    - source_sha: ${ISO_SOURCE_SHA:-（未读到，按 sha256 批准）}
    - 将 ISO 写入 USB / 通过 IPMI 挂载，从该介质启动到 live 环境

  步骤 2：在 live 环境调用 install-to-disk-ab.sh 重装 A/B 布局
    - 安装器入口: ${INSTALLER_PATH}
    - edition profile: ${EDITION_PROFILE_PATH}
    - 命令示例（按实际磁盘/profile/镜像路径替换）:
        ${INSTALLER_PATH} \\
          --disk <target-device> \\
          --edition-profile ${EDITION_PROFILE_PATH} \\
          --rootfs-image <rootfs.ext4> \\
          --boot-artifacts <boot-dir> \\
          --recovery-image <recovery.squashfs>
    - 危险：清空目标磁盘；需 root；写盘前自动检查最小容量

  步骤 3：首启进入新 A/B 系统
    - 重启进入新装的 rootfs_a 槽
    - agentos-boot-commit.service 将运行健康门禁并 mark-good

  步骤 4：调用 import-supported-data.sh 导入受支持的数据和配置
    - 导入器入口: ${IMPORTER_PATH}
    - 备份目录:   ${BACKUP_TARGET}
    - 命令示例:
        ${IMPORTER_PATH} --backup-target ${BACKUP_TARGET} --yes

  步骤 5（导入后）：运行 verify-first-boot.sh 与 establish-baseline.sh 留证
    - verify-first-boot.sh --backup-target ${BACKUP_TARGET}
    - establish-baseline.sh --backup-target ${BACKUP_TARGET}
==========================================================================

STEPS

agentos_log_ok "reinstall_ab_iso_steps_printed" "manual steps above; auto_write=false"

# ── 5. 写 reinstall-plan.json ───────────────────────────────────────────────
PLAN_PATH="${BACKUP_TARGET}/reinstall-plan.json"
python3 - "${PLAN_PATH}" "${ISO_PATH}" "${ISO_SHA256}" "${ISO_SOURCE_SHA:-}" \
    "${APPROVED}" "${APPROVAL_MATCH}" "${APPLY}" \
    "${INSTALLER_PATH}" "${IMPORTER_PATH}" "${EDITION_PROFILE_PATH}" "${BACKUP_TARGET}" <<'PY'
import json, sys, datetime
(out, iso, sha, ssha, approved, match, apply,
 installer, importer, profile, bt) = sys.argv[1:12]
doc = {
    "schema": "agentos.legacy_reinstall_plan/v1",
    "generated_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "iso_path": iso,
    "iso_sha256": sha,
    "iso_source_sha": ssha or None,
    "approved": approved == "true",
    "approval_match": match,
    "apply": apply == "1",
    "auto_write": False,
    "manual_steps": [
        {"step": 1, "action": "boot_from_iso", "iso": iso},
        {"step": 2, "action": "call_install_to_disk_ab",
         "entrypoint": installer, "edition_profile": profile,
         "note": "operator substitutes actual --disk/--rootfs-image/--boot-artifacts/--recovery-image"},
        {"step": 3, "action": "first_boot_new_ab_system"},
        {"step": 4, "action": "call_import_supported_data",
         "entrypoint": importer, "backup_target": bt, "flag": "--yes"},
        {"step": 5, "action": "verify_first_boot_and_establish_baseline",
         "backup_target": bt},
    ],
}
with open(out, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False, sort_keys=True)
    f.write("\n")
print(f"OK: wrote {out}")
PY

if [[ "${APPLY}" -ne 1 ]]; then
    agentos_log_warn "reinstall_ab_iso_dry_run" \
        "dry-run complete; --yes would additionally verify ISO integrity (done) and prep import args; never auto-writes disk"
    exit "${AGENTOS_EXIT_OK}"
fi

# --yes 模式：已校验 ISO 完整性 + 批准清单；准备 import 调用参数（不写盘）
agentos_log_ok "reinstall_ab_iso_ready" \
    "ISO validated + approved; import args prepared; disk write remains a manual operator step (plan=${PLAN_PATH})"
exit "${AGENTOS_EXIT_OK}"
