#!/usr/bin/env bash
# AgentOS X — Server → Desktop edition transition (shell 池入口)
#
# Task 17: 受控 edition transition 编排脚本。Server 设备不必重装 ISO 即可
# 通过签名的 server-to-desktop full bundle 切换到 Desktop edition。
#
# 编排流程：
#   1. 校验 channel manifest（transition=true / edition_from=server / edition_to=desktop）
#   2. 通过 agentos-updated D-Bus Check 拉取并验签 manifest
#   3. Download 签名 bundle（外层 Ed25519 + 内层 RAUC X.509/CMS）
#   4. Install 到 inactive slot（内部走 preflight → snapshot → RAUC install → verify）
#   5. （--yes 时）RequestReboot，一次重启进入 Desktop
#   6. 重启后由 agentos-boot-commit.service 运行 Desktop 健康门禁并 commit
#      失败则自动 rollback 到原 Server 槽与其数据快照
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/分区大小，均通过参数或 channel manifest 注入
#   - 退出码使用 AGENTOS_EXIT_* 常量（对齐 agentos-update-core::UpdateErrorCode）
#   - 结构化日志走 agentos_log_*
#   - 默认 dry-run；--yes 才真正触发 reboot
#
# 用法：
#   server-to-desktop.sh \
#     --channel-manifest <path-to-latest.json> \
#     --target-version <ver> \
#     [--yes]
set -euo pipefail

# shellcheck source=/dev/null
source "$(dirname "$0")/../lib/agentos-common.sh"

# ── D-Bus 常量（与 apps/agentos-updated/src/dbus_service.rs 对齐） ────────────
DBUS_SERVICE="cloud.aiagentnet.UpdateManager"
DBUS_OBJECT_PATH="/cloud/aiagentnet/UpdateManager"
DBUS_INTERFACE="cloud.aiagentnet.UpdateManager"

# ── 参数解析 ─────────────────────────────────────────────────────────────────
CHANNEL_MANIFEST=""
TARGET_VERSION=""
APPLY=0  # 默认 dry-run；--yes 才真正执行 reboot

usage() {
    cat >&2 <<USAGE
Usage: server-to-desktop.sh --channel-manifest <path> --target-version <ver> [--yes]

Required:
  --channel-manifest <path>  path to channel manifest (latest.json) for the
                             server-to-desktop transition bundle
  --target-version <ver>     target Desktop image version string

Optional:
  --yes                      actually invoke RequestReboot (default: dry-run,
                             stops after Install succeeds)
  -h, --help                 show this help
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --channel-manifest) CHANNEL_MANIFEST="$2"; shift 2 ;;
        --target-version)   TARGET_VERSION="$2"; shift 2 ;;
        --yes)              APPLY=1; shift ;;
        -h|--help)          usage; exit "${AGENTOS_EXIT_OK}" ;;
        *)
            agentos_log_error "edition_transition_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

if [[ -z "${CHANNEL_MANIFEST}" ]]; then
    agentos_log_error "edition_transition_arg" "missing required --channel-manifest"
    usage
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
if [[ -z "${TARGET_VERSION}" ]]; then
    agentos_log_error "edition_transition_arg" "missing required --target-version"
    usage
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
if [[ ! -f "${CHANNEL_MANIFEST}" ]]; then
    agentos_log_error "edition_transition_arg" \
        "channel manifest not found: ${CHANNEL_MANIFEST}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_info "edition_transition_start" \
    "manifest=${CHANNEL_MANIFEST} target_version=${TARGET_VERSION} apply=${APPLY}"

# ── 1. 校验 channel manifest 是 server-to-desktop transition bundle ──────────
# 必填字段：transition=true / edition_from=server / edition_to=desktop
MANIFEST_TRANSITION="$(jq -r '.transition // false' "${CHANNEL_MANIFEST}")"
MANIFEST_EDITION_FROM="$(jq -r '.edition_from // empty' "${CHANNEL_MANIFEST}")"
MANIFEST_EDITION_TO="$(jq -r '.edition_to // empty' "${CHANNEL_MANIFEST}")"
MANIFEST_EDITION="$(jq -r '.edition // empty' "${CHANNEL_MANIFEST}")"
MANIFEST_BUNDLE_URL="$(jq -r '.bundle_url // empty' "${CHANNEL_MANIFEST}")"
MANIFEST_BUNDLE_SHA256="$(jq -r '.bundle_sha256 // empty' "${CHANNEL_MANIFEST}")"
MANIFEST_BUNDLE_SIZE="$(jq -r '.bundle_size // 0' "${CHANNEL_MANIFEST}")"
MANIFEST_OTA_VER="$(jq -r '.ota_ver // 0' "${CHANNEL_MANIFEST}")"

if [[ "${MANIFEST_TRANSITION}" != "true" ]]; then
    agentos_log_error "edition_transition_manifest" \
        "manifest.transition=${MANIFEST_TRANSITION} (expected true)"
    exit "${AGENTOS_EXIT_EDITION_TRANSITION_NOT_ALLOWED}"
fi
if [[ "${MANIFEST_EDITION_FROM}" != "server" ]]; then
    agentos_log_error "edition_transition_manifest" \
        "manifest.edition_from=${MANIFEST_EDITION_FROM} (expected server)"
    exit "${AGENTOS_EXIT_EDITION_TRANSITION_NOT_ALLOWED}"
fi
if [[ "${MANIFEST_EDITION_TO}" != "desktop" ]]; then
    agentos_log_error "edition_transition_manifest" \
        "manifest.edition_to=${MANIFEST_EDITION_TO} (expected desktop)"
    exit "${AGENTOS_EXIT_EDITION_TRANSITION_NOT_ALLOWED}"
fi
if [[ "${MANIFEST_EDITION}" != "desktop" ]]; then
    agentos_log_error "edition_transition_manifest" \
        "manifest.edition=${MANIFEST_EDITION} (expected desktop — target edition)"
    exit "${AGENTOS_EXIT_EDITION_TRANSITION_NOT_ALLOWED}"
fi
if [[ -z "${MANIFEST_BUNDLE_URL}" || "${MANIFEST_BUNDLE_URL}" == "null" ]]; then
    agentos_log_error "edition_transition_manifest" "manifest missing bundle_url"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "edition_transition_manifest_verified" \
    "transition=true edition_from=server edition_to=desktop ota_ver=${MANIFEST_OTA_VER} bundle=${MANIFEST_BUNDLE_URL}"

# ── 2. agentos-updated D-Bus Check（拉取并验签 manifest） ────────────────────
# 调用 UpdateManager.Check(channel) — daemon 会拉取 channel manifest 并验签
# 这里我们传 manifest 的 URL 所在 channel（实际由 daemon 解析）
# 由于 channel manifest 已经在本地，这里仅做 sanity check：
# daemon 的 Check() 会重新拉取最新 channel manifest 并比对
agentos_log_info "edition_transition_dbus_check" "calling UpdateManager.Check"

if ! command -v gdbus >/dev/null 2>&1; then
    agentos_log_error "edition_transition_dbus" "gdbus binary not found"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

# Check 方法接受 channel 字符串（空字符串表示默认 channel）
CHECK_RESULT="$(gdbus call --system \
    --dest "${DBUS_SERVICE}" \
    --object-path "${DBUS_OBJECT_PATH}" \
    --method "${DBUS_INTERFACE}.Check" \
    "" 2>&1)" || {
    agentos_log_error "edition_transition_dbus_check_failed" "${CHECK_RESULT}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
}
agentos_log_ok "edition_transition_dbus_check_done" "result=${CHECK_RESULT}"

# ── 3. Download 签名 bundle ──────────────────────────────────────────────────
# 调用 UpdateManager.Download(target_version) — daemon 下载并验签
agentos_log_info "edition_transition_dbus_download" \
    "calling UpdateManager.Download version=${TARGET_VERSION}"

DOWNLOAD_OUTPUT="$(gdbus call --system \
    --dest "${DBUS_SERVICE}" \
    --object-path "${DBUS_OBJECT_PATH}" \
    --method "${DBUS_INTERFACE}.Download" \
    "${TARGET_VERSION}" 2>&1)" || {
    agentos_log_error "edition_transition_dbus_download_failed" "${DOWNLOAD_OUTPUT}"
    exit "${AGENTOS_EXIT_DOWNLOAD}"
}
agentos_log_ok "edition_transition_dbus_download_done" "bundle_sha256=${MANIFEST_BUNDLE_SHA256} size=${MANIFEST_BUNDLE_SIZE}"

# ── 4. Install 到 inactive slot（preflight → snapshot → RAUC install → verify） ─
# 调用 UpdateManager.Install(target_version) — daemon 编排：
#   preflight (空间/供电/磁盘/快照/服务可迁移性/etc drift)
#   → PG-safe snapshot (deploy/data/pg-safe-snapshot.sh)
#   → RAUC install to inactive slot (内层 X.509/CMS 验签 + 写槽)
#   → verify written slot digest
#   → set next boot
agentos_log_info "edition_transition_dbus_install" \
    "calling UpdateManager.Install version=${TARGET_VERSION}"

INSTALL_OUTPUT="$(gdbus call --system \
    --dest "${DBUS_SERVICE}" \
    --object-path "${DBUS_OBJECT_PATH}" \
    --method "${DBUS_INTERFACE}.Install" \
    "${TARGET_VERSION}" 2>&1)" || {
    agentos_log_error "edition_transition_dbus_install_failed" "${INSTALL_OUTPUT}"
    # 失败时拉取 failure report 供诊断
    FAILURE_REPORT="$(gdbus call --system \
        --dest "${DBUS_SERVICE}" \
        --object-path "${DBUS_OBJECT_PATH}" \
        --method "${DBUS_INTERFACE}.GetFailureReport" \
        "latest" 2>&1 || true)"
    agentos_log_error "edition_transition_failure_report" "${FAILURE_REPORT}"
    exit "${AGENTOS_EXIT_SLOT_WRITE}"
}
agentos_log_ok "edition_transition_dbus_install_done" "inactive slot written + verified"

# ── 5. 查询状态（应为 ready_to_reboot） ──────────────────────────────────────
STATUS_OUTPUT="$(gdbus call --system \
    --dest "${DBUS_SERVICE}" \
    --object-path "${DBUS_OBJECT_PATH}" \
    --method "${DBUS_INTERFACE}.GetStatus" 2>&1)" || {
    agentos_log_warn "edition_transition_dbus_status_failed" "${STATUS_OUTPUT}"
    # 状态查询失败不阻断流程
    STATUS_OUTPUT="(unavailable)"
}
agentos_log_ok "edition_transition_status" "phase=ready_to_reboot (expected) raw=${STATUS_OUTPUT}"

# ── 6. RequestReboot（仅 --yes 时执行） ───────────────────────────────────────
# 默认 dry-run：打印计划，不重启
if [[ "${APPLY}" -ne 1 ]]; then
    agentos_log_warn "edition_transition_dry_run" \
        "dry-run complete; pass --yes to invoke RequestReboot (one reboot into Desktop)"
    agentos_log_info "edition_transition_plan" \
        "next: agentos-updated RequestReboot → reboot → agentos-boot-commit.service runs Desktop health gates → mark_good or rollback_to_server"
    exit "${AGENTOS_EXIT_OK}"
fi

agentos_log_info "edition_transition_dbus_reboot" "calling UpdateManager.RequestReboot"

REBOOT_OUTPUT="$(gdbus call --system \
    --dest "${DBUS_SERVICE}" \
    --object-path "${DBUS_OBJECT_PATH}" \
    --method "${DBUS_INTERFACE}.RequestReboot" 2>&1)" || {
    agentos_log_error "edition_transition_dbus_reboot_failed" "${REBOOT_OUTPUT}"
    exit "${AGENTOS_EXIT_BOOT_ENTRY}"
}

agentos_log_ok "edition_transition_reboot_requested" \
    "one reboot will enter Desktop slot; agentos-boot-commit.service will run Desktop health gates"

# ── 后置说明（重启后由 systemd 自动接管） ─────────────────────────────────────
# 重启后：
#   - 新槽首启 → agentos-boot-commit.service 运行 Desktop 追加健康门禁
#     (display-manager + Control Center + System UI + Talk/IM + 通知 smoke)
#   - 健康门全过 → mark_good (committed)
#   - 任一门禁失败 → rollback_pending → 恢复 Server slot + bound data snapshot
#     (deploy/migration/rollback.sh + pg-restore-snapshot.sh)
agentos_log_ok "edition_transition_complete" \
    "Server → Desktop transition initiated; commit/rollback decided by agentos-boot-commit.service after reboot"

exit "${AGENTOS_EXIT_OK}"
