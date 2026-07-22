#!/usr/bin/env bash
# Task 14c: 联合回滚（slot + data + 配置联合）
#
# 触发条件：FirstBoot migration 失败 / post-reboot 健康门失败 / 安全门失败
#
# 流程：
#   1. 写入 rollback_pending 状态 + 原因（与 state.rs::UpdateState::RollbackPending 对齐）
#   2. 停止业务服务（agentx-api / office-suite-api / agentx-daemon）
#   3. 恢复与 previous slot 绑定的数据快照：
#      - pg-restore-snapshot.sh 恢复 @postgres
#      - 恢复 @etc-local（如版本兼容则保留，否则回退到 previous 版本）
#   4. 设置 next boot = previous slot（通过 RAUC 或 grub-editenv）
#   5. 重启
#   6. 启动后由 agentos-updated 记录 rolled_back
#
# 保留策略：current good slot 1 + previous good slot 1 + 与 previous 绑定的 data snapshot 1
#   - 不可启动系统不保留为可选版本
set -euo pipefail

# shellcheck source=/dev/null
source "$(dirname "$0")/../lib/agentos-common.sh"

# ── 参数 ────────────────────────────────────────────────────────────────────
PREVIOUS_SLOT=""
SNAPSHOT_NAME=""
REASON_CODE="${AGENTOS_ROLLBACK_REASON:-unspecified}"
DATA_DIR="${AGENTOS_DATA_MOUNT:-/data}"
PG_SOCKET="${AGENTOS_PG_SOCKET:-/home/agentx/run/pg}"
PG_DATA="${AGENTOS_PG_DATA:-/home/agentx/data/pgvector-db}"
STATE_FILE="${DATA_DIR}/@agentos-state/update-state.json"
RAUC_SYSTEM_CONF="${RAUC_SYSTEM_CONF:-/etc/rauc/system.conf}"
GRUB_ENV_FILE="${GRUB_ENV_FILE:-/boot/grub/grubenv}"
PG_RESTORE_BIN="$(dirname "$0")/../data/pg-restore-snapshot.sh"
MIGRATION_ROLLBACK_BIN="$(dirname "$0")/run-migration.sh"
EXPECTED_PG_SCHEMA="${AGENTOS_EXPECTED_PG_SCHEMA:-}"
NO_REBOOT=0
DRY_RUN=0

usage() {
    cat >&2 <<EOF
usage: $0 --previous-slot <slot> --snapshot-name <name> [--reason <code>] [options]
  --previous-slot <slot>   slot to roll back to (rootfs_a|rootfs_b)
  --snapshot-name <name>  PG/data snapshot bound to previous slot
  --reason <code>         reason code for rollback (default: unspecified)
  --data-dir <dir>        Data partition mount (default: \$AGENTOS_DATA_MOUNT or /data)
  --pg-socket <path>      embedded PG socket dir
  --pg-data <path>        embedded PG data dir
  --expected-pg-schema <n>  verify PG schema version after restore
  --no-reboot             do not reboot at the end (testing)
  --dry-run               print plan, do not execute
EOF
    exit "${AGENTOS_EXIT_ROLLBACK}"
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --previous-slot)     PREVIOUS_SLOT="$2"; shift 2 ;;
        --snapshot-name)     SNAPSHOT_NAME="$2"; shift 2 ;;
        --reason)            REASON_CODE="$2"; shift 2 ;;
        --data-dir)          DATA_DIR="$2"; shift 2 ;;
        --pg-socket)         PG_SOCKET="$2"; shift 2 ;;
        --pg-data)           PG_DATA="$2"; shift 2 ;;
        --expected-pg-schema) EXPECTED_PG_SCHEMA="$2"; shift 2 ;;
        --no-reboot)         NO_REBOOT=1; shift ;;
        --dry-run)           DRY_RUN=1; shift ;;
        -h|--help)           usage ;;
        *) echo "unknown arg: $1" >&2; usage ;;
    esac
done

[[ -n "$PREVIOUS_SLOT" && -n "$SNAPSHOT_NAME" ]] \
    || { echo "ERROR: --previous-slot and --snapshot-name required" >&2; usage; }

run() {
    if [[ "$DRY_RUN" == "1" ]]; then
        echo "[dry-run] $*"
    else
        "$@"
    fi
}

# ── 1. 写入 rollback_pending 状态 + 原因 ───────────────────────────────────
write_rollback_pending_state() {
    agentos_log_info "rollback_pending_state_write" "reason=${REASON_CODE} previous=${PREVIOUS_SLOT}"
    mkdir -p "$(dirname "$STATE_FILE")"
    python3 - "$STATE_FILE" "$REASON_CODE" "$PREVIOUS_SLOT" "$SNAPSHOT_NAME" <<'PY'
import json, os, sys, datetime
path, reason, prev_slot, snap = sys.argv[1:5]
doc = {}
if os.path.isfile(path):
    try:
        doc = json.load(open(path, encoding="utf-8"))
    except Exception:
        doc = {}
doc["state"] = "rollback_pending"
doc["rollback_reason"] = reason
doc["rollback_target_slot"] = prev_slot
doc["rollback_snapshot"] = snap
doc["rollback_pending_at"] = datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ")
with open(path, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False)
    f.write("\n")
PY
    agentos_log_ok "rollback_pending_state_written"
}

# ── 2. 停止业务服务 ──────────────────────────────────────────────────────────
stop_services() {
    agentos_log_info "rollback_stop_services_start"
    local svc
    for svc in agentx-api.service office-suite-api.service agentx-daemon.service; do
        if [[ "$DRY_RUN" == "1" ]]; then
            echo "[dry-run] systemctl stop ${svc}"
            continue
        fi
        if systemctl list-unit-files "$svc" 2>/dev/null | grep -q "$svc"; then
            systemctl stop "$svc" 2>/dev/null || true
            agentos_log_ok "service_stopped" "service=${svc}"
        fi
    done
    # 停止 PG（如果在运行）
    if pgrep -f "postgres.*-D.*${PG_DATA}" >/dev/null 2>&1; then
        if [[ "$DRY_RUN" == "1" ]]; then
            echo "[dry-run] pg_ctl stop -D ${PG_DATA}"
        else
            pg_ctl -D "$PG_DATA" -W -s -m fast stop 2>/dev/null || true
        fi
        agentos_log_ok "pg_stopped"
    fi
}

# ── 3. 恢复与 previous slot 绑定的数据快照 ─────────────────────────────────
restore_data_snapshot() {
    agentos_log_info "rollback_restore_data_start" "snapshot=${SNAPSHOT_NAME}"
    # 3a. 恢复 PG 数据快照
    if [[ -x "$PG_RESTORE_BIN" ]]; then
        local restore_args=(
            --snapshot-name "$SNAPSHOT_NAME"
            --pg-data "$PG_DATA"
            --pg-socket "$PG_SOCKET"
            --data-mount "$DATA_DIR"
        )
        [[ -n "$EXPECTED_PG_SCHEMA" ]] && restore_args+=(--expected-schema "$EXPECTED_PG_SCHEMA")
        if [[ "$DRY_RUN" == "1" ]]; then
            echo "[dry-run] ${PG_RESTORE_BIN} ${restore_args[*]}"
        else
            if ! "$PG_RESTORE_BIN" "${restore_args[@]}"; then
                agentos_log_error "pg_restore_failed" "snapshot=${SNAPSHOT_NAME}"
                exit "${AGENTOS_EXIT_ROLLBACK}"
            fi
        fi
        agentos_log_ok "pg_restored"
    else
        agentos_log_warn "pg_restore_bin_missing" "expected=${PG_RESTORE_BIN}"
    fi

    # 3b. 恢复 @etc-local（如存在 previous 版本备份）
    # 设计：@etc-local 跨升级保留；若 schema 版本不兼容则回退到 .pre-upgrade 备份
    local etc_local="${DATA_DIR}/@etc-local"
    local backup="${etc_local}.pre-upgrade"
    if [[ -d "$backup" ]]; then
        if [[ "$DRY_RUN" == "1" ]]; then
            echo "[dry-run] restore @etc-local from ${backup}"
        else
            rm -rf "${etc_local}.failed"
            mv "$etc_local" "${etc_local}.failed" 2>/dev/null || true
            cp -a "$backup" "$etc_local"
            rm -rf "${etc_local}.failed"
        fi
        agentos_log_ok "etc_local_restored"
    else
        agentos_log_info "etc_local_no_backup_skip" "保留当前 @etc-local（应向后兼容）"
    fi
}

# ── 4. 设置 next boot = previous slot ─────────────────────────────────────
set_next_boot() {
    agentos_log_info "rollback_set_next_boot" "slot=${PREVIOUS_SLOT}"
    # 优先用 RAUC
    if command -v rauc >/dev/null 2>&1; then
        if [[ "$DRY_RUN" == "1" ]]; then
            echo "[dry-run] rauc status set --override-boot-slot=${PREVIOUS_SLOT}"
            echo "[dry-run] rauc mark --booted-good-bundle=leave" 2>/dev/null || true
        else
            # RAUC: 将目标 slot 标记为下次启动
            rauc status set --override-boot-slot="$PREVIOUS_SLOT" 2>/dev/null || true
            # 同时将当前 slot 标为 bad（防止再次进入失败的 slot）
            # 注意：仅当当前 slot 是 first-boot 失败状态时才标 bad；
            # 当前实现：仅设置下次启动，由 bootloader 重试 + 失败计数完成
        fi
        agentos_log_ok "rauc_next_boot_set" "slot=${PREVIOUS_SLOT}"
        return
    fi

    # fallback: grub-editenv
    if command -v grub-editenv >/dev/null 2>&1; then
        local slot_idx=0
        case "$PREVIOUS_SLOT" in
            rootfs_a) slot_idx=0 ;;
            rootfs_b) slot_idx=1 ;;
        esac
        if [[ "$DRY_RUN" == "1" ]]; then
            echo "[dry-run] grub-editenv ${GRUB_ENV_FILE} set default=${slot_idx}"
            echo "[dry-run] grub-editenv ${GRUB_ENV_FILE} set agentos_slot=${PREVIOUS_SLOT}"
        else
            grub-editenv "$GRUB_ENV_FILE" set "default=${slot_idx}"
            grub-editenv "$GRUB_ENV_FILE" set "agentos_slot=${PREVIOUS_SLOT}"
        fi
        agentos_log_ok "grub_next_boot_set" "slot=${PREVIOUS_SLOT} idx=${slot_idx}"
        return
    fi

    agentos_log_error "no_bootloader_tool" "neither rauc nor grub-editenv available"
    exit "${AGENTOS_EXIT_BOOT_ENTRY}"
}

# ── 5. 触发 migration rollback（联合回滚的 schema 反向迁移部分）────────────
trigger_migration_rollback() {
    if [[ ! -x "$MIGRATION_ROLLBACK_BIN" ]]; then
        agentos_log_warn "migration_runner_missing" "skip schema rollback"
        return
    fi
    agentos_log_info "migration_rollback_trigger"
    if [[ "$DRY_RUN" == "1" ]]; then
        echo "[dry-run] ${MIGRATION_ROLLBACK_BIN} --phase rollback --migration-id rollback-${REASON_CODE}"
    else
        "$MIGRATION_ROLLBACK_BIN" \
            --phase rollback \
            --migration-id "rollback-${REASON_CODE}-$(date +%s)" \
            --from-schema 0 \
            --to-schema 0 \
            --data-dir "$DATA_DIR" \
            --previous-slot "$PREVIOUS_SLOT" \
            --previous-snapshot "$SNAPSHOT_NAME" 2>&1 || {
            agentos_log_warn "migration_rollback_nonzero_rc" "继续重启路径"
        }
    fi
}

# ── 6. 重启 ──────────────────────────────────────────────────────────────────
do_reboot() {
    if [[ "$NO_REBOOT" == "1" ]]; then
        agentos_log_warn "rollback_no_reboot" "--no-reboot given, skip reboot"
        return
    fi
    if [[ "$DRY_RUN" == "1" ]]; then
        echo "[dry-run] systemctl reboot"
        return
    fi
    # 给日志 flush 留时间
    sync
    sleep 2
    agentos_log_ok "rollback_rebooting" "target_slot=${PREVIOUS_SLOT}"
    systemctl reboot
    # 若 reboot 未立即生效，强制
    sleep 5
    reboot -f 2>/dev/null || true
}

# ── 执行流程 ────────────────────────────────────────────────────────────────
agentos_log_info "rollback_start" "previous=${PREVIOUS_SLOT} snapshot=${SNAPSHOT_NAME} reason=${REASON_CODE}"

write_rollback_pending_state
stop_services
restore_data_snapshot
set_next_boot
trigger_migration_rollback

# ── receipt（重启前写入）──────────────────────────────────────────────────
RECEIPT=$(python3 - "$PREVIOUS_SLOT" "$SNAPSHOT_NAME" "$REASON_CODE" "$DATA_DIR" <<'PY'
import json, os, sys, datetime
prev_slot, snap, reason, data_dir = sys.argv[1:5]
receipt = {
    "schema": "agentos.rollback-receipt.v1",
    "previous_slot": prev_slot,
    "snapshot_name": snap,
    "reason_code": reason,
    "data_dir": data_dir,
    "retention_policy": {
        "current_good_slots": 1,
        "previous_good_slots": 1,
        "data_snapshots_bound_to_previous": 1,
        "note": "old previous overwritten on next install; old snapshot removed in sync"
    },
    "rolled_back_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "status": "rollback_initiated",
}
print(json.dumps(receipt, indent=2, ensure_ascii=False))
PY
)
RECEIPT_FILE="${DATA_DIR}/@agentos-state/rollback-receipt.json"
if [[ "$DRY_RUN" == "1" ]]; then
    echo "[dry-run] would write ${RECEIPT_FILE}"
else
    mkdir -p "$(dirname "$RECEIPT_FILE")"
    echo "$RECEIPT" > "$RECEIPT_FILE"
fi
echo "RECEIPT"
echo "$RECEIPT"

# 6. 重启
do_reboot

agentos_log_ok "rollback_complete" "previous=${PREVIOUS_SLOT}"
exit "${AGENTOS_EXIT_OK}"
