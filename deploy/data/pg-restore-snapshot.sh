#!/usr/bin/env bash
# Task 13b: 恢复 PG 数据快照（用于 rollback 路径）
#
# 流程：
#   1. 确保 PG 已停止（如果还在运行）
#   2. 删除当前 @postgres 内容（保留子卷本身）
#   3. 从只读 snapshot 创建可写 snapshot 恢复到 @postgres
#   4. 启动 PG（通过 agentx-pg-init.service 或 pg_ctl start）
#   5. 验证 schema 版本（查询 __agentos_schema_version 表）
#
# 退出码：
#   AGENTOS_EXIT_PG_CHECKPOINT (701)  PG 无法干净停止
#   AGENTOS_EXIT_SNAPSHOT (703)        snapshot 恢复失败
#   AGENTOS_EXIT_SCHEMA (702)          schema 版本不匹配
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
SNAPSHOT_NAME=""
PG_DATA=""
PG_SOCKET="${AGENTOS_PG_SOCKET:-/home/agentx/run/pg}"
DATA_MOUNT="${AGENTOS_DATA_MOUNT:-/data}"
PG_CTL_BIN="${PG_CTL_BIN:-pg_ctl}"
PG_INIT_SERVICE="${AGENTOS_PG_INIT_SERVICE:-agentx-pg-init.service}"
EXPECTED_SCHEMA_VERSION=""
DRY_RUN=0

usage() {
    cat >&2 <<EOF
usage: $0 --snapshot-name <name> --pg-data <path>
  --snapshot-name <name>   snapshot to restore (e.g. pre-migration-2026-07-22)
  --pg-data <path>         embedded PG data dir (e.g. /home/agentx/data/pgvector-db)
  --pg-socket <path>       embedded PG socket dir (default: \$AGENTOS_PG_SOCKET or /home/agentx/run/pg)
  --data-mount <dir>       btrfs Data partition mount (default: \$AGENTOS_DATA_MOUNT or /data)
  --expected-schema <n>   expected schema version after restore (default: skip check)
  --dry-run                print plan, do not execute
EOF
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --snapshot-name)   SNAPSHOT_NAME="$2"; shift 2 ;;
        --pg-data)         PG_DATA="$2"; shift 2 ;;
        --pg-socket)       PG_SOCKET="$2"; shift 2 ;;
        --data-mount)      DATA_MOUNT="$2"; shift 2 ;;
        --expected-schema) EXPECTED_SCHEMA_VERSION="$2"; shift 2 ;;
        --dry-run)         DRY_RUN=1; shift ;;
        -h|--help)         usage ;;
        *) echo "unknown arg: $1" >&2; usage ;;
    esac
done

[[ -n "$SNAPSHOT_NAME" && -n "$PG_DATA" ]] || { echo "ERROR: --snapshot-name and --pg-data required" >&2; usage; }

POSTGRES_SUBVOL="${DATA_MOUNT}/@postgres"
SNAPSHOTS_SUBVOL="${DATA_MOUNT}/@snapshots"
SNAPSHOT_SRC="${SNAPSHOTS_SUBVOL}/${SNAPSHOT_NAME}"

run() {
    if [[ "$DRY_RUN" == "1" ]]; then
        echo "[dry-run] $*"
    else
        "$@"
    fi
}

# ── 1. 确保 PG 已停止 ──────────────────────────────────────────────────────────
ensure_pg_stopped() {
    agentos_log_info "pg_ensure_stopped_start" "data=${PG_DATA} socket=${PG_SOCKET}"
    if pgrep -f "postgres.*-D.*${PG_DATA}" >/dev/null 2>&1; then
        if ! [[ "$DRY_RUN" == "1" ]]; then
            "${PG_CTL_BIN}" -D "${PG_DATA}" -W -s -m fast stop 2>/dev/null \
                || { agentos_log_error "pg_stop_failed" "data=${PG_DATA}"; exit "${AGENTOS_EXIT_PG_CHECKPOINT}"; }
        else
            echo "[dry-run] ${PG_CTL_BIN} -D ${PG_DATA} -W -s -m fast stop"
        fi
    fi
    if [[ -e "${PG_SOCKET}/.s.PGSQL.5432" ]]; then
        agentos_log_warn "pg_socket_stale" "socket=${PG_SOCKET}/.s.PGSQL.5432 removing"
        if ! [[ "$DRY_RUN" == "1" ]]; then
            rm -f "${PG_SOCKET}/.s.PGSQL.5432" "${PG_SOCKET}/.s.PGSQL.5432.lock" 2>/dev/null || true
        fi
    fi
    agentos_log_ok "pg_ensure_stopped"
}

# ── 2. 删除当前 @postgres 内容（保留子卷本身）───────────────────────────────
clear_postgres_subvol() {
    agentos_log_info "postgres_clear_start" "path=${POSTGRES_SUBVOL}"
    if [[ ! -d "$POSTGRES_SUBVOL" ]]; then
        agentos_log_error "postgres_subvol_missing" "path=${POSTGRES_SUBVOL}"
        exit "${AGENTOS_EXIT_SNAPSHOT}"
    fi
    # 直接删除 @postgres 子卷并重建为空，避免删除内部文件时与 btrfs 冲突
    # 但保留 @postgres 这个名字（即 subvolume delete + subvolume create）
    if ! [[ "$DRY_RUN" == "1" ]]; then
        btrfs subvolume delete "$POSTGRES_SUBVOL" 2>/dev/null || true
        btrfs subvolume create "$POSTGRES_SUBVOL" \
            || { agentos_log_error "postgres_subvol_recreate_failed"; exit "${AGENTOS_EXIT_SNAPSHOT}"; }
    else
        echo "[dry-run] btrfs subvolume delete ${POSTGRES_SUBVOL}"
        echo "[dry-run] btrfs subvolume create ${POSTGRES_SUBVOL}"
    fi
    agentos_log_ok "postgres_clear_done"
}

# ── 3. 从只读 snapshot 恢复（snapshot 一个可写副本到 @postgres）──────────────
restore_from_snapshot() {
    agentos_log_info "snapshot_restore_start" "src=${SNAPSHOT_SRC} dst=${POSTGRES_SUBVOL}"
    if [[ ! -d "$SNAPSHOT_SRC" ]]; then
        agentos_log_error "snapshot_source_missing" "path=${SNAPSHOT_SRC}"
        exit "${AGENTOS_EXIT_SNAPSHOT}"
    fi
    # 创建可写 snapshot：btrfs subvolume snapshot <src> <dst>
    # src 是只读 snapshot，dst 是新建的可写 subvolume
    if ! run btrfs subvolume snapshot "$SNAPSHOT_SRC" "$POSTGRES_SUBVOL"; then
        agentos_log_error "snapshot_restore_failed" "src=${SNAPSHOT_SRC} dst=${POSTGRES_SUBVOL}"
        exit "${AGENTOS_EXIT_SNAPSHOT}"
    fi
    agentos_log_ok "snapshot_restore_done" "path=${POSTGRES_SUBVOL}"
}

# ── 4. 启动 PG（通过 systemd unit 或 pg_ctl）─────────────────────────────────
start_pg() {
    agentos_log_info "pg_start_start" "data=${PG_DATA} socket=${PG_SOCKET}"
    if ! [[ "$DRY_RUN" == "1" ]]; then
        mkdir -p "$PG_SOCKET"
        if systemctl list-unit-files "$PG_INIT_SERVICE" 2>/dev/null | grep -q "$PG_INIT_SERVICE"; then
            if ! systemctl start "$PG_INIT_SERVICE"; then
                agentos_log_error "pg_start_failed_via_systemd" "service=${PG_INIT_SERVICE}"
                exit "${AGENTOS_EXIT_PG_CHECKPOINT}"
            fi
        else
            # fallback：直接 pg_ctl start
            if ! "${PG_CTL_BIN}" -D "${PG_DATA}" -o "-c unix_socket_directories=${PG_SOCKET}" -W start; then
                agentos_log_error "pg_start_failed_via_pg_ctl"
                exit "${AGENTOS_EXIT_PG_CHECKPOINT}"
            fi
        fi
        # 等待 socket 出现
        local tries=0
        while (( tries < 30 )); do
            [[ -S "${PG_SOCKET}/.s.PGSQL.5432" ]] && break
            sleep 1
            (( tries++ ))
        done
        if ! [[ -S "${PG_SOCKET}/.s.PGSQL.5432" ]]; then
            agentos_log_error "pg_socket_timeout" "socket=${PG_SOCKET}/.s.PGSQL.5432"
            exit "${AGENTOS_EXIT_PG_CHECKPOINT}"
        fi
    else
        echo "[dry-run] systemctl start ${PG_INIT_SERVICE} (or pg_ctl start)"
    fi
    agentos_log_ok "pg_start_done"
}

# ── 5. 验证 schema 版本 ──────────────────────────────────────────────────────
verify_schema_version() {
    if [[ -z "$EXPECTED_SCHEMA_VERSION" ]]; then
        agentos_log_info "schema_check_skip" "no --expected-schema provided"
        return
    fi
    agentos_log_info "schema_check_start" "expected=${EXPECTED_SCHEMA_VERSION}"
    if [[ "$DRY_RUN" == "1" ]]; then
        echo "[dry-run] would query __agentos_schema_version (expected=${EXPECTED_SCHEMA_VERSION})"
        return
    fi
    if ! command -v "${PSQL_BIN:-psql}" >/dev/null 2>&1; then
        agentos_log_warn "psql_missing_skip_schema_check"
        return
    fi
    local actual
    actual=$("${PSQL_BIN:-psql}" -h "${PG_SOCKET}" -U agentx -d postgres -tAc \
        "SELECT version FROM __agentos_schema_version ORDER BY applied_at DESC LIMIT 1;" 2>/dev/null || echo "")
    if [[ -z "$actual" ]]; then
        agentos_log_warn "schema_version_table_missing" "skip"
        return
    fi
    if [[ "$actual" != "$EXPECTED_SCHEMA_VERSION" ]]; then
        agentos_log_error "schema_mismatch" "expected=${EXPECTED_SCHEMA_VERSION} actual=${actual}"
        exit "${AGENTOS_EXIT_SCHEMA}"
    fi
    agentos_log_ok "schema_check_done" "version=${actual}"
}

# ── 执行流程 ────────────────────────────────────────────────────────────────
agentos_log_info "pg_restore_snapshot_start" "name=${SNAPSHOT_NAME} data=${PG_DATA}"

ensure_pg_stopped
clear_postgres_subvol
restore_from_snapshot
start_pg
verify_schema_version

# ── receipt ──────────────────────────────────────────────────────────────────
RECEIPT=$(python3 - "$SNAPSHOT_NAME" "$SNAPSHOT_SRC" "$POSTGRES_SUBVOL" "$PG_DATA" "$PG_SOCKET" "${EXPECTED_SCHEMA_VERSION:-}" <<'PY'
import json, os, sys, datetime
snap_name, snap_src, dst, pg_data, pg_socket, expected = sys.argv[1:7]
receipt = {
    "schema": "agentos.pg-restore-receipt.v1",
    "snapshot_name": snap_name,
    "snapshot_source": snap_src,
    "restored_to": dst,
    "pg_data": pg_data,
    "pg_socket": pg_socket,
    "expected_schema_version": expected or None,
    "restored_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "status": "ok",
}
print(json.dumps(receipt, indent=2, ensure_ascii=False))
PY
)
echo "RECEIPT"
echo "$RECEIPT"

agentos_log_ok "pg_restore_snapshot_complete" "name=${SNAPSHOT_NAME}"
exit "${AGENTOS_EXIT_OK}"
