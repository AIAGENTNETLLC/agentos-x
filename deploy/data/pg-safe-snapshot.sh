#!/usr/bin/env bash
# Task 13: PG 安全停机快照（pre-upgrade）
#
# 流程：
#   1. 停止写入服务（systemctl stop agentx-api / office-suite-api；D-Bus 通知 agentx-api）
#   2. 等待 PG 干净 checkpoint + shutdown（pg_ctl stop -W -D <data_dir> 或 SQL CHECKPOINT; SHUTDOWN;）
#   3. 验证 PG 已停止（socket 不存在 + 进程不存在）
#   4. 创建只读 Btrfs snapshot：@postgres → @snapshots/<snapshot_name>
#   5. 写入 snapshot metadata JSON（绑定到 target slot/version）
#   6. 任一步骤失败 → 取消切换，current good slot 继续运行
#
# 退出码：
#   AGENTOS_EXIT_PG_CHECKPOINT (701)  checkpoint/shutdown 失败
#   AGENTOS_EXIT_SNAPSHOT (703)        snapshot 创建失败
#   AGENTOS_EXIT_SERVICE_QUIESCE (404) 写入服务无法停止
set -euo pipefail

# agentos-common: 烤入绝对路径优先
_agentos_common=""
for _c in \
  /usr/local/lib/agentos-x/agentos-common.sh \
  /usr/local/lib/agentos-common.sh \
  "$(cd "$(dirname "$0")" 2>/dev/null && pwd)/agentos-common.sh" \
  "$(cd "$(dirname "$0")" 2>/dev/null && pwd)/../lib/agentos-common.sh"
do
  if [[ -n "$_c" && -f "$_c" ]]; then
    _agentos_common="$_c"
    break
  fi
done
[[ -n "$_agentos_common" ]] || { echo "ERROR: agentos-common.sh not found" >&2; exit 1; }
# shellcheck source=/dev/null
source "$_agentos_common"

# ── 参数 ────────────────────────────────────────────────────────────────────
PG_SOCKET=""
PG_DATA=""
SNAPSHOT_NAME=""
TARGET_SLOT=""
TARGET_VERSION=""
DATA_MOUNT="${AGENTOS_DATA_MOUNT:-/data}"
QUIESCE_TIMEOUT="${AGENTOS_QUIESCE_TIMEOUT:-30}"
PG_CTL_BIN="${PG_CTL_BIN:-pg_ctl}"
PSQL_BIN="${PSQL_BIN:-psql}"
DRY_RUN=0

usage() {
    cat >&2 <<EOF
usage: $0 --pg-socket <path> --pg-data <path> --snapshot-name <name> --target-slot <slot> --target-version <ver>
  --pg-socket <path>   embedded PG socket dir (e.g. /home/agentx/run/pg)
  --pg-data <path>     embedded PG data dir (e.g. /home/agentx/data/pgvector-db)
  --snapshot-name <id> snapshot identifier (e.g. pre-migration-2026-07-22)
  --target-slot <slot> A/B slot the snapshot is bound to (rootfs_a|rootfs_b)
  --target-version <ver>  target image version string
  --data-mount <dir>   btrfs Data partition mount (default: \$AGENTOS_DATA_MOUNT or /data)
  --dry-run            print plan, do not execute
EOF
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --pg-socket)     PG_SOCKET="$2"; shift 2 ;;
        --pg-data)       PG_DATA="$2"; shift 2 ;;
        --snapshot-name) SNAPSHOT_NAME="$2"; shift 2 ;;
        --target-slot)   TARGET_SLOT="$2"; shift 2 ;;
        --target-version) TARGET_VERSION="$2"; shift 2 ;;
        --data-mount)    DATA_MOUNT="$2"; shift 2 ;;
        --dry-run)       DRY_RUN=1; shift ;;
        -h|--help)       usage ;;
        *) echo "unknown arg: $1" >&2; usage ;;
    esac
done

[[ -n "$PG_SOCKET" && -n "$PG_DATA" && -n "$SNAPSHOT_NAME" && -n "$TARGET_SLOT" && -n "$TARGET_VERSION" ]] \
    || { echo "ERROR: missing required args" >&2; usage; }

POSTGRES_SUBVOL="${DATA_MOUNT}/@postgres"
SNAPSHOTS_SUBVOL="${DATA_MOUNT}/@snapshots"
SNAPSHOT_DEST="${SNAPSHOTS_SUBVOL}/${SNAPSHOT_NAME}"

run() {
    if [[ "$DRY_RUN" == "1" ]]; then
        echo "[dry-run] $*"
    else
        "$@"
    fi
}

# ── 1. 停止写入服务（agentx-api + office-suite-api）─────────────────────
quiesce_services() {
    agentos_log_info "service_quiesce_start" "services=agentx-api,office-suite-api timeout=${QUIESCE_TIMEOUT}s"
    local svc
    for svc in agentx-api.service office-suite-api.service; do
        if [[ "$DRY_RUN" == "1" ]]; then
            echo "[dry-run] systemctl stop ${svc}"
            continue
        fi
        if systemctl list-unit-files "${svc}" 2>/dev/null | grep -q "${svc}"; then
            if ! timeout "${QUIESCE_TIMEOUT}s" systemctl stop "${svc}"; then
                agentos_log_error "service_quiesce_failed" "service=${svc}"
                exit "${AGENTOS_EXIT_SERVICE_QUIESCE}"
            fi
            agentos_log_ok "service_quiesce_done" "service=${svc}"
        else
            agentos_log_warn "service_not_present" "service=${svc} skip stop"
        fi
    done
    # D-Bus 通知 agentx-api（如服务已停，仅尝试；失败忽略）
    if ! [[ "$DRY_RUN" == "1" ]]; then
        if command -v dbus-send >/dev/null 2>&1; then
            dbus-send --system --dest=com.agentos.AgentxApi \
                --type=method_call /com/agentos/AgentxApi \
                com.agentos.AgentxApi.NotifyQuiesce string:"${SNAPSHOT_NAME}" \
                2>/dev/null || agentos_log_warn "dbus_notify_failed" "skip"
        fi
    fi
}

# ── 2. 干净 checkpoint + shutdown ────────────────────────────────────────────
checkpoint_and_shutdown_pg() {
    agentos_log_info "pg_checkpoint_start" "socket=${PG_SOCKET} data=${PG_DATA}"

    # 优先：用 psql 触发 CHECKPOINT 然后通过 pg_ctl 停止
    if [[ "$DRY_RUN" != "1" ]]; then
        # 尝试连接 socket 跑 CHECKPOINT（不阻塞后续 shutdown）
        if [[ -S "${PG_SOCKET}/.s.PGSQL.5432" ]]; then
            "${PSQL_BIN}" -h "${PG_SOCKET}" -U agentx -d postgres \
                -c "CHECKPOINT;" 2>/dev/null || agentos_log_warn "pg_checkpoint_sql_failed" "continue to pg_ctl stop"
        fi
    fi

    # pg_ctl stop -W 等待干净 shutdown（-m fast 是默认，等待活动连接结束）
    if ! run "${PG_CTL_BIN}" -D "${PG_DATA}" -W -s -m fast stop; then
        agentos_log_error "pg_checkpoint_failed" "pg_ctl stop returned non-zero"
        exit "${AGENTOS_EXIT_PG_CHECKPOINT}"
    fi
    agentos_log_ok "pg_checkpoint_done"
}

# ── 3. 验证 PG 已停止 ────────────────────────────────────────────────────────
verify_pg_stopped() {
    agentos_log_info "pg_verify_stopped_start"
    local still_running=0

    # socket 不应存在
    if [[ -e "${PG_SOCKET}/.s.PGSQL.5432" ]]; then
        agentos_log_error "pg_socket_still_present" "socket=${PG_SOCKET}/.s.PGSQL.5432"
        still_running=1
    fi

    # 进程不应存在
    if pgrep -f "postgres.*-D.*${PG_DATA}" >/dev/null 2>&1; then
        agentos_log_error "pg_process_still_present" "data=${PG_DATA}"
        still_running=1
    fi

    if [[ "$still_running" == "1" ]]; then
        exit "${AGENTOS_EXIT_PG_CHECKPOINT}"
    fi
    agentos_log_ok "pg_verify_stopped"
}

# ── 4. 创建只读 Btrfs snapshot ──────────────────────────────────────────────
create_btrfs_snapshot() {
    agentos_log_info "btrfs_snapshot_start" "src=${POSTGRES_SUBVOL} dst=${SNAPSHOT_DEST}"
    if [[ ! -d "$POSTGRES_SUBVOL" ]]; then
        agentos_log_error "postgres_subvol_missing" "path=${POSTGRES_SUBVOL}"
        exit "${AGENTOS_EXIT_SNAPSHOT}"
    fi
    if [[ -e "$SNAPSHOT_DEST" ]]; then
        agentos_log_warn "snapshot_exists_overwriting" "path=${SNAPSHOT_DEST}"
        if ! [[ "$DRY_RUN" == "1" ]]; then
            btrfs subvolume delete "$SNAPSHOT_DEST" 2>/dev/null || true
        fi
    fi
    # -r 只读快照（升级前必备）
    if ! run btrfs subvolume snapshot -r "$POSTGRES_SUBVOL" "$SNAPSHOT_DEST"; then
        agentos_log_error "btrfs_snapshot_failed" "src=${POSTGRES_SUBVOL} dst=${SNAPSHOT_DEST}"
        exit "${AGENTOS_EXIT_SNAPSHOT}"
    fi
    agentos_log_ok "btrfs_snapshot_done" "path=${SNAPSHOT_DEST}"
}

# ── 5. 写入 snapshot metadata JSON ──────────────────────────────────────────
write_snapshot_metadata() {
    local meta_path="${SNAPSHOT_DEST}/.agentos-snapshot-meta.json"
    agentos_log_info "snapshot_meta_write" "path=${meta_path}"
    if [[ "$DRY_RUN" == "1" ]]; then
        echo "[dry-run] would write ${meta_path}"
        return
    fi
    # 只读快照无法直接写入 metadata；改写到 @snapshots/<name>.meta.json 旁路文件
    meta_path="${SNAPSHOTS_SUBVOL}/${SNAPSHOT_NAME}.meta.json"
    python3 - "$meta_path" "$SNAPSHOT_NAME" "$SNAPSHOT_DEST" "$TARGET_SLOT" "$TARGET_VERSION" "$PG_DATA" <<'PY'
import json, os, sys, datetime, subprocess
out_path, snap_name, snap_path, slot, version, pg_data = sys.argv[1:7]
def sh(args):
    try:
        return subprocess.run(args, capture_output=True, text=True, check=False).stdout.strip()
    except Exception:
        return ""
pg_version = ""
vf = os.path.join(pg_data, "PG_VERSION")
if os.path.isfile(vf):
    with open(vf, encoding="utf-8") as f:
        pg_version = f.read().strip()
doc = {
    "schema": "agentos.pg-snapshot.v1",
    "snapshot_name": snap_name,
    "snapshot_path": snap_path,
    "target_slot": slot,
    "target_version": version,
    "pg_data_source": pg_data,
    "pg_major": pg_version,
    "schema_version_hint": 1,
    "readonly": True,
    "created_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "btrfs_uuid": sh(["btrfs","subvolume","show",snap_path]),
}
os.makedirs(os.path.dirname(out_path), exist_ok=True)
with open(out_path, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False)
    f.write("\n")
PY
    agentos_log_ok "snapshot_meta_written" "path=${meta_path}"
}

# ── 6. 失败回滚取消（如果上一步失败，本函数应使 snapshot 不可用）────────────
# 当前实现：步骤 4 之前任意失败都已 exit，本函数仅在 snapshot 完成后清理
# previous slot 的旧 snapshot（保留策略：current + previous + snapshot 各 1）
retire_old_snapshots() {
    if [[ "$DRY_RUN" == "1" ]]; then
        echo "[dry-run] would retire snapshots older than previous-good for slot=${TARGET_SLOT}"
        return
    fi
    # 简化策略：保留最近 2 个 snapshot（current-good 的 + previous-good 的）
    local count
    count=$(find "${SNAPSHOTS_SUBVOL}" -maxdepth 1 -name "${TARGET_SLOT}-*" -type d 2>/dev/null | wc -l | tr -d ' ')
    if (( count > 2 )); then
        # 删除最旧的（按 mtime 排序）
        find "${SNAPSHOTS_SUBVOL}" -maxdepth 1 -name "${TARGET_SLOT}-*" -type d -printf '%T@ %p\n' 2>/dev/null \
            | sort -n | head -n $((count - 2)) | awk '{print $2}' | while read -r old; do
                agentos_log_warn "snapshot_retire" "path=${old}"
                btrfs subvolume delete "$old" 2>/dev/null || true
                rm -f "${old}.meta.json" 2>/dev/null || true
            done
    fi
}

# ── 执行流程 ────────────────────────────────────────────────────────────────
agentos_log_info "pg_safe_snapshot_start" "name=${SNAPSHOT_NAME} slot=${TARGET_SLOT} version=${TARGET_VERSION}"

quiesce_services
checkpoint_and_shutdown_pg
verify_pg_stopped
create_btrfs_snapshot
write_snapshot_metadata
retire_old_snapshots

# ── receipt ──────────────────────────────────────────────────────────────────
RECEIPT=$(python3 - "$SNAPSHOT_NAME" "$SNAPSHOT_DEST" "$TARGET_SLOT" "$TARGET_VERSION" "$PG_DATA" "$PG_SOCKET" <<'PY'
import json, os, sys, datetime
snap_name, snap_path, slot, version, pg_data, pg_socket = sys.argv[1:7]
pg_version = ""
vf = os.path.join(pg_data, "PG_VERSION")
if os.path.isfile(vf):
    with open(vf, encoding="utf-8") as f:
        pg_version = f.read().strip()
receipt = {
    "schema": "agentos.pg-snapshot-receipt.v1",
    "snapshot_name": snap_name,
    "snapshot_path": snap_path,
    "target_slot": slot,
    "target_version": version,
    "pg_major": pg_version,
    "pg_data": pg_data,
    "pg_socket": pg_socket,
    "schema_version_hint": 1,
    "created_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "status": "ok",
}
print(json.dumps(receipt, indent=2, ensure_ascii=False))
PY
)
echo "RECEIPT"
echo "$RECEIPT"

agentos_log_ok "pg_safe_snapshot_complete" "name=${SNAPSHOT_NAME}"
exit "${AGENTOS_EXIT_OK}"
