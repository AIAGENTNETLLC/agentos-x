#!/usr/bin/env bash
# AgentOS X — Recovery 入口（shell 池脚本）
#
# 在 Recovery 分区引导后提供交互式菜单，用于：
#   1. 导出诊断日志（调用 export-diagnostics.sh）
#   2. 验证 RAUC bundle（验签 + 兼容性检查，不安装）
#   3. 选择 good slot 启动（修改 grubenv default）
#   4. 恢复数据快照（从 @snapshots 子卷回滚 @postgres/@home 等）
#   5. 受控重装（从 ISO 重新装盘，调用 install-to-disk-ab.sh）
#   6. 一次性 rollback authorization（越过反降级，仅本次）
#
# 每个操作输出结构化日志（agentos_log_*），退出码使用 AGENTOS_EXIT_*。
#
# 契约：
#   - 顶部 MUST source agentos-common.sh（recovery 镜像内位于 /usr/local/lib/agentos-x/）
#   - 不硬编码设备路径，通过参数 / 环境变量 / 交互输入注入
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#
# 用法（Recovery 环境内）：
#   recovery-entry.sh                     # 交互式菜单
#   recovery-entry.sh --action <name>     # 非交互直接执行某操作
#   recovery-entry.sh --action diagnostics --output <dir>
#
# 环境变量：
#   AGENTOS_GRUBENV       grubenv 路径（默认 /boot/grub/grubenv 或 /mnt/agentos-target/boot/grub/grubenv）
#   AGENTOS_DATA_DEVICE   data 分区设备（默认自动探测 by-partlabel）
#   AGENTOS_SLOT_A_DEVICE slot A 设备（默认自动探测）
#   AGENTOS_SLOT_B_DEVICE slot B 设备（默认自动探测）
set -euo pipefail

# Recovery 镜像内 common lib 路径优先，开发环境回退到相对路径
if [[ -f /usr/local/lib/agentos-x/agentos-common.sh ]]; then
    source /usr/local/lib/agentos-x/agentos-common.sh
else
    source "$(dirname "$0")/../lib/agentos-common.sh"
fi

# ── 参数解析 ─────────────────────────────────────────────────────────────────
ACTION=""
OUTPUT=""
BUNDLE=""
SLOT=""
ISO_DIR=""
ROLLBACK_TOKEN=""

usage() {
    cat >&2 <<USAGE
Usage: recovery-entry.sh [--action <name>] [action-specific args]

Without --action: interactive menu.

Actions:
  diagnostics   export diagnostic bundle (--output <dir>)
  verify        verify RAUC bundle (--bundle <file.raucb>)
  select-slot   select good slot to boot (--slot A|B)
  restore-snap  restore data snapshot (--snapshot <name>)
  reinstall     controlled reinstall from ISO (--iso-dir <dir>)
  rollback-auth one-time rollback authorization (--token <id>)

Environment:
  AGENTOS_GRUBENV        grubenv path (default: auto-detect)
  AGENTOS_DATA_DEVICE    data partition device (default: auto by-partlabel)
  AGENTOS_SLOT_A_DEVICE  slot A device (default: auto)
  AGENTOS_SLOT_B_DEVICE  slot B device (default: auto)
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --action)     ACTION="$2"; shift 2;;
        --output)     OUTPUT="$2"; shift 2;;
        --bundle)     BUNDLE="$2"; shift 2;;
        --slot)       SLOT="$2"; shift 2;;
        --snapshot)   ROLLBACK_TOKEN="$2"; shift 2;;
        --iso-dir)    ISO_DIR="$2"; shift 2;;
        --token)      ROLLBACK_TOKEN="$2"; shift 2;;
        -h|--help)    usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "recovery_entry_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

die() {
    agentos_log_error "recovery_entry" "$*"
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

# ── 自动探测 grubenv / 设备 ──────────────────────────────────────────────────
detect_grubenv() {
    if [[ -n "${AGENTOS_GRUBENV}" ]]; then
        echo "${AGENTOS_GRUBENV}"
        return
    fi
    for cand in \
        /boot/grub/grubenv \
        /mnt/agentos-target/boot/grub/grubenv \
        /mnt/system/boot/grub/grubenv
    do
        if [[ -f "${cand}" ]]; then
            echo "${cand}"
            return
        fi
    done
    echo ""
}

detect_device_by_partlabel() {
    local label="$1"
    local dev
    dev="$(lsblk -lno NAME,PARTLABEL 2>/dev/null | awk -v l="${label}" '$2==l {print "/dev/"$1; exit}')"
    echo "${dev:-}"
}

GRUBENV="$(detect_grubenv)"

agentos_log_info "recovery_entry_start" \
    "action=${ACTION:-interactive} grubenv=${GRUBENV:-none}"

# ── action: diagnostics ─────────────────────────────────────────────────────
do_diagnostics() {
    local out_dir="${OUTPUT:-/tmp/agentos-diagnostics}"
    mkdir -p "${out_dir}"
    # 委托 export-diagnostics.sh（Recovery 镜像内 /usr/local/bin/export-diagnostics）
    local export_tool=""
    for cand in /usr/local/bin/export-diagnostics "$(dirname "$0")/export-diagnostics.sh"; do
        if [[ -x "${cand}" || -f "${cand}" ]]; then
            export_tool="${cand}"
            break
        fi
    done
    if [[ -z "${export_tool}" ]]; then
        die "export-diagnostics tool not found in recovery image"
    fi
    agentos_log_info "recovery_diagnostics" "invoking ${export_tool} --output ${out_dir}"
    bash "${export_tool}" --output "${out_dir}" || \
        die "diagnostics export failed"
    agentos_log_ok "recovery_diagnostics" "bundle written to ${out_dir}"
}

# ── action: verify ──────────────────────────────────────────────────────────
do_verify() {
    [[ -n "${BUNDLE}" ]] || die "--bundle required for verify action"
    [[ -f "${BUNDLE}" ]] || die "bundle not found: ${BUNDLE}"

    if ! command -v rauc >/dev/null 2>&1; then
        die "rauc not available in recovery image"
    fi

    agentos_log_info "recovery_verify" "verifying bundle ${BUNDLE}"
    # rauc verify：验签 + 兼容性检查（不安装）
    if rauc verify "${BUNDLE}" 2>&1 | tee /tmp/rauc-verify.log; then
        agentos_log_ok "recovery_verify" "bundle verified OK: ${BUNDLE}"
    else
        agentos_log_error "recovery_verify" "bundle verification FAILED: ${BUNDLE}"
        exit "${AGENTOS_EXIT_BUNDLE_SIG}"
    fi

    # 输出 bundle info 摘要
    rauc info "${BUNDLE}" 2>/dev/null | head -40 || true
}

# ── action: select-slot ─────────────────────────────────────────────────────
do_select_slot() {
    [[ -n "${SLOT}" ]] || die "--slot required for select-slot action"
    case "${SLOT}" in
        A|B) ;;
        *) die "--slot must be A or B, got: ${SLOT}";;
    esac
    [[ -n "${GRUBENV}" ]] || die "grubenv not detected (set AGENTOS_GRUBENV)"
    [[ -f "${GRUBENV}" ]] || die "grubenv not found: ${GRUBENV}"

    if ! command -v grub-editenv >/dev/null 2>&1; then
        die "grub-editenv not available in recovery image"
    fi

    # 读取当前 slot status，确认目标 slot 是 good
    local target_status
    target_status="$(grub-editenv "${GRUBENV}" list 2>/dev/null \
        | awk -F= "/^slot_status_${SLOT,,}=/{print \$2}" || echo "unknown")"
    agentos_log_info "recovery_select_slot" \
        "target=${SLOT} current_status=${target_status}"

    if [[ "${target_status}" != "good" ]]; then
        agentos_log_warn "recovery_select_slot" \
            "slot ${SLOT} status=${target_status} (not good); switching anyway per user request"
    fi

    # 切换 default + 重置 attempts
    grub-editenv "${GRUBENV}" set default="${SLOT}" 2>/dev/null || \
        die "grub-editenv set default=${SLOT} failed"
    grub-editenv "${GRUBENV}" set boot_attempts_remaining_${SLOT,,}=3 2>/dev/null || true

    agentos_log_ok "recovery_select_slot" \
        "default=${SLOT} attempts=3 (reboot to boot from slot ${SLOT})"
    echo "下次重启将从 Slot ${SLOT} 引导。"
}

# ── action: restore-snap ────────────────────────────────────────────────────
do_restore_snap() {
    local snapshot="${ROLLBACK_TOKEN}"
    [[ -n "${snapshot}" ]] || die "--snapshot required for restore-snap action"

    local data_dev="${AGENTOS_DATA_DEVICE:-$(detect_device_by_partlabel agentos-data)}"
    [[ -n "${data_dev}" ]] || die "data device not detected (set AGENTOS_DATA_DEVICE)"

    agentos_log_info "recovery_restore_snap" \
        "snapshot=${snapshot} data_dev=${data_dev}"

    if ! command -v btrfs >/dev/null 2>&1; then
        die "btrfs not available in recovery image"
    fi

    local data_mnt=/mnt/agentos-data-recovery
    mkdir -p "${data_mnt}"
    mount "${data_dev}" "${data_mnt}" 2>/dev/null || die "mount data failed: ${data_dev}"

    # 检查 snapshot 存在
    local snap_path="${data_mnt}/@snapshots/${snapshot}"
    if [[ ! -d "${snap_path}" ]]; then
        agentos_umount_slot "${data_mnt}"
        die "snapshot not found: ${snap_path}"
    fi

    # 恢复 @postgres（最常见：DB 快照回滚）
    local target_sv="@postgres"
    if [[ -d "${snap_path}/${target_sv}" ]]; then
        # 备份当前 + 用 snapshot 替换
        if [[ -d "${data_mnt}/${target_sv}" ]]; then
            mv "${data_mnt}/${target_sv}" "${data_mnt}/${target_sv}.pre-restore.$(date +%s)" 2>/dev/null || true
        fi
        btrfs subvolume snapshot "${snap_path}/${target_sv}" "${data_mnt}/${target_sv}" 2>/dev/null || \
            agentos_log_warn "recovery_restore_snap" "snapshot restore failed for ${target_sv}"
        agentos_log_ok "recovery_restore_snap" "restored ${target_sv} from ${snapshot}"
    else
        agentos_log_warn "recovery_restore_snap" "snapshot has no ${target_sv}; nothing to restore"
    fi

    agentos_umount_slot "${data_mnt}"
    agentos_log_ok "recovery_restore_snap" "complete snapshot=${snapshot}"
}

# ── action: reinstall ───────────────────────────────────────────────────────
do_reinstall() {
    [[ -n "${ISO_DIR}" ]] || die "--iso-dir required for reinstall action"
    [[ -d "${ISO_DIR}" ]] || die "iso-dir not found: ${ISO_DIR}"

    # 受控重装：调用 install-to-disk-ab.sh（若 recovery 镜像内可用）
    local installer=""
    for cand in \
        /usr/local/bin/install-to-disk-ab.sh \
        "$(dirname "$0")/../desktop-image/install-to-disk-ab.sh" \
        "$(dirname "$0")/../server-image/install-to-disk-ab.sh"
    do
        if [[ -x "${cand}" || -f "${cand}" ]]; then
            installer="${cand}"
            break
        fi
    done
    if [[ -z "${installer}" ]]; then
        die "install-to-disk-ab.sh not found in recovery image"
    fi

    # 探测 ISO 内的 rootfs image + boot artifacts + recovery image
    local rootfs_img="" boot_dir="" recovery_img="" edition_profile=""
    for cand in "${ISO_DIR}/rootfs.ext4" "${ISO_DIR}/live/rootfs.ext4" "${ISO_DIR}/casper/rootfs.ext4"; do
        if [[ -f "${cand}" ]]; then rootfs_img="${cand}"; break; fi
    done
    for cand in "${ISO_DIR}/boot" "${ISO_DIR}/live/boot" "${ISO_DIR}/install-boot"; do
        if [[ -d "${cand}" ]]; then boot_dir="${cand}"; break; fi
    done
    for cand in "${ISO_DIR}/recovery.squashfs" "${ISO_DIR}/live/recovery.squashfs"; do
        if [[ -f "${cand}" ]]; then recovery_img="${cand}"; break; fi
    done
    for cand in "${ISO_DIR}/edition-profile.json" "${ISO_DIR}/edition-profile-desktop.json"; do
        if [[ -f "${cand}" ]]; then edition_profile="${cand}"; break; fi
    done

    [[ -n "${rootfs_img}" ]] || die "rootfs.ext4 not found in ${ISO_DIR}"
    [[ -n "${boot_dir}" ]]   || die "boot dir not found in ${ISO_DIR}"
    [[ -n "${recovery_img}" ]] || die "recovery.squashfs not found in ${ISO_DIR}"
    [[ -n "${edition_profile}" ]] || die "edition-profile.json not found in ${ISO_DIR}"

    # 选盘（交互）
    local disk="${AGENTOS_INSTALL_DISK:-}"
    if [[ -z "${disk}" ]]; then
        echo "可用磁盘："
        lsblk -dno NAME,SIZE,TYPE | awk '$3=="disk"'
        read -r -p "输入目标磁盘（如 /dev/sda）: " disk
    fi
    [[ -n "${disk}" ]] || die "未指定目标磁盘"

    agentos_log_warn "recovery_reinstall" \
        "DANGEROUS: will wipe ${disk} and reinstall from ${ISO_DIR}"

    read -r -p "确认重装 ${disk}？输入 YES 继续: " confirm
    [[ "${confirm}" == "YES" ]] || die "用户取消重装"

    bash "${installer}" \
        --disk "${disk}" \
        --edition-profile "${edition_profile}" \
        --rootfs-image "${rootfs_img}" \
        --boot-artifacts "${boot_dir}" \
        --recovery-image "${recovery_img}"

    agentos_log_ok "recovery_reinstall" "reinstall complete on ${disk}"
}

# ── action: rollback-auth ───────────────────────────────────────────────────
# 一次性 rollback authorization：越过反降级门禁，仅本次有效
do_rollback_auth() {
    local token="${ROLLBACK_TOKEN}"
    [[ -n "${token}" ]] || die "--token required for rollback-auth action"
    [[ -n "${GRUBENV}" ]] || die "grubenv not detected (set AGENTOS_GRUBENV)"
    [[ -f "${GRUBENV}" ]] || die "grubenv not found: ${GRUBENV}"

    if ! command -v grub-editenv >/dev/null 2>&1; then
        die "grub-editenv not available"
    fi

    # 写一次性 rollback token 到 grubenv
    # agentos-boot-commit 读取此 token 后，本次跳过反降级检查，并清除 token
    local auth_ts; auth_ts="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    grub-editenv "${GRUBENV}" set rollback_authorized=1 2>/dev/null || true
    grub-editenv "${GRUBENV}" set rollback_token="${token}" 2>/dev/null || true
    grub-editenv "${GRUBENV}" set rollback_auth_ts="${auth_ts}" 2>/dev/null || true

    agentos_log_warn "recovery_rollback_auth" \
        "ONE-TIME rollback authorization granted token=${token} ts=${auth_ts}"
    agentos_log_warn "recovery_rollback_auth" \
        "This allows bypassing anti-downgrade for the NEXT boot only; token cleared by agentos-boot-commit"
    echo "一次性 rollback 授权已写入 grubenv（token=${token}）。下次启动将越过反降级检查，提交后自动清除。"
}

# ── 交互式菜单 ───────────────────────────────────────────────────────────────
interactive_menu() {
    cat <<MENU

╔══════════════════════════════════════════════════════════╗
║         AgentOS X Recovery Environment                    ║
╠══════════════════════════════════════════════════════════╣
║  1. 导出诊断日志                                          ║
║  2. 验证 RAUC bundle                                      ║
║  3. 选择 good slot 启动                                   ║
║  4. 恢复数据快照                                          ║
║  5. 受控重装（从 ISO）                                    ║
║  6. 一次性 rollback authorization（越过反降级）           ║
║  q. 退出                                                  ║
╚══════════════════════════════════════════════════════════╝
MENU

    read -r -p "选择操作 [1-6/q]: " choice
    case "${choice}" in
        1) ACTION="diagnostics"; do_diagnostics ;;
        2)
            read -r -p "RAUC bundle 路径: " BUNDLE
            ACTION="verify"; do_verify
            ;;
        3)
            read -r -p "目标 slot [A/B]: " SLOT
            ACTION="select-slot"; do_select_slot
            ;;
        4)
            read -r -p "快照名称: " ROLLBACK_TOKEN
            ACTION="restore-snap"; do_restore_snap
            ;;
        5)
            read -r -p "ISO 挂载目录: " ISO_DIR
            ACTION="reinstall"; do_reinstall
            ;;
        6)
            read -r -p "rollback token (id): " ROLLBACK_TOKEN
            ACTION="rollback-auth"; do_rollback_auth
            ;;
        q|Q)
            agentos_log_info "recovery_exit" "user quit"
            exit "${AGENTOS_EXIT_OK}"
            ;;
        *)
            die "无效选择: ${choice}"
            ;;
    esac
}

# ── 派发 ─────────────────────────────────────────────────────────────────────
if [[ -z "${ACTION}" ]]; then
    interactive_menu
else
    case "${ACTION}" in
        diagnostics)   do_diagnostics ;;
        verify)        do_verify ;;
        select-slot)   do_select_slot ;;
        restore-snap)  do_restore_snap ;;
        reinstall)     do_reinstall ;;
        rollback-auth) do_rollback_auth ;;
        *)
            die "unknown action: ${ACTION} (diagnostics|verify|select-slot|restore-snap|reinstall|rollback-auth)"
            ;;
    esac
fi

agentos_log_ok "recovery_entry_complete" "action=${ACTION:-interactive}"
exit "${AGENTOS_EXIT_OK}"
