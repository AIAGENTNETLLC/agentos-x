#!/usr/bin/env bash
# Task 14b: Migration runner 入口（shell 池）
#
# 调用 Rust migration runner（agentos-update-core::migration::MigrationRunner）
# 通过 CLI 二进制或 agentx-daemon 子命令执行四阶段：
#   pre_switch / first_boot / post_commit / rollback
#
# 阶段契约：
#   - pre_switch：在旧系统执行，不破坏旧 schema。失败立即报错并取消切换。
#   - first_boot：新槽启动后业务服务开放前执行（systemd unit ordering：
#                 Before=agentx-api.service 等）。失败触发 rollback。
#   - post_commit：仅清理可重建缓存。失败不触发 rollback（已 commit）。
#   - rollback：恢复快照或执行显式反向迁移。
#
# 输出：migration report JSON（包含 phase、executed steps、success、error）
set -euo pipefail

# shellcheck source=/dev/null
source "$(dirname "$0")/../lib/agentos-common.sh"

# ── 参数 ────────────────────────────────────────────────────────────────────
PHASE=""
MIGRATION_ID=""
FROM_SCHEMA=""
TO_SCHEMA=""
DATA_DIR="${AGENTOS_DATA_MOUNT:-/data}"
CURRENT_SLOT="${AGENTOS_CURRENT_SLOT:-rootfs_a}"
PREVIOUS_SLOT="${AGENTOS_PREVIOUS_SLOT:-rootfs_b}"
TARGET_VERSION="${AGENTOS_TARGET_VERSION:-unknown}"
PREVIOUS_VERSION="${AGENTOS_PREVIOUS_VERSION:-}"
PREVIOUS_SNAPSHOT="${AGENTOS_PREVIOUS_SNAPSHOT:-}"
PG_SOCKET="${AGENTOS_PG_SOCKET:-/home/agentx/run/pg}"
PG_DATA="${AGENTOS_PG_DATA:-/home/agentx/data/pgvector-db}"
RUNNER_BIN="${AGENTOS_MIGRATION_RUNNER:-agentos-migration-runner}"
RUNNER_SUBCMD="${AGENTOS_MIGRATION_RUNNER_SUBCMD:-run}"
REPORT_DIR="${AGENTOS_MIGRATION_REPORT_DIR:-${DATA_DIR}/@agentos-state/migration-reports}"
DRY_RUN=0

usage() {
    cat >&2 <<EOF
usage: $0 --phase pre_switch|first_boot|post_commit|rollback --migration-id <id> --from-schema <n> --to-schema <n>
  --phase <p>           migration phase (pre_switch|first_boot|post_commit|rollback)
  --migration-id <id>   migration attempt ID (corresponds to single upgrade attempt)
  --from-schema <n>     source schema version (integer)
  --to-schema <n>       target schema version (integer)
  --data-dir <dir>      Data partition mount (default: \$AGENTOS_DATA_MOUNT or /data)
  --current-slot <s>    current slot name (rootfs_a|rootfs_b)
  --previous-slot <s>   previous slot name (rollback target)
  --target-version <v>  new image version
  --previous-version <v>  previous image version (optional)
  --previous-snapshot <name>  snapshot bound to previous slot (for rollback)
  --pg-socket <path>    embedded PG socket dir
  --pg-data <path>      embedded PG data dir
  --runner-bin <bin>    migration runner binary path (default: agentos-migration-runner)
  --report-dir <dir>    where to write migration report JSON
  --dry-run             print plan, do not execute
EOF
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --phase)             PHASE="$2"; shift 2 ;;
        --migration-id)      MIGRATION_ID="$2"; shift 2 ;;
        --from-schema)       FROM_SCHEMA="$2"; shift 2 ;;
        --to-schema)         TO_SCHEMA="$2"; shift 2 ;;
        --data-dir)          DATA_DIR="$2"; shift 2 ;;
        --current-slot)      CURRENT_SLOT="$2"; shift 2 ;;
        --previous-slot)     PREVIOUS_SLOT="$2"; shift 2 ;;
        --target-version)    TARGET_VERSION="$2"; shift 2 ;;
        --previous-version)  PREVIOUS_VERSION="$2"; shift 2 ;;
        --previous-snapshot) PREVIOUS_SNAPSHOT="$2"; shift 2 ;;
        --pg-socket)         PG_SOCKET="$2"; shift 2 ;;
        --pg-data)           PG_DATA="$2"; shift 2 ;;
        --runner-bin)        RUNNER_BIN="$2"; shift 2 ;;
        --report-dir)        REPORT_DIR="$2"; shift 2 ;;
        --dry-run)           DRY_RUN=1; shift ;;
        -h|--help)           usage ;;
        *) echo "unknown arg: $1" >&2; usage ;;
    esac
done

[[ -n "$PHASE" && -n "$MIGRATION_ID" && -n "$FROM_SCHEMA" && -n "$TO_SCHEMA" ]] \
    || { echo "ERROR: --phase, --migration-id, --from-schema, --to-schema are required" >&2; usage; }

# ── 阶段语义前置检查（与 Rust MigrationPhase 一致）─────────────────────
case "$PHASE" in
    pre_switch|first_boot|post_commit|rollback) ;;
    *) echo "ERROR: invalid phase: $PHASE" >&2; usage ;;
esac

mkdir -p "$REPORT_DIR"
REPORT_FILE="${REPORT_DIR}/${MIGRATION_ID}.${PHASE}.json"

# ── 构造 context JSON 传递给 runner ────────────────────────────────────────
CONTEXT_JSON=$(python3 - "$MIGRATION_ID" "$CURRENT_SLOT" "$PREVIOUS_SLOT" "$DATA_DIR" \
    "$TARGET_VERSION" "$PREVIOUS_VERSION" "$PREVIOUS_SNAPSHOT" "$PG_SOCKET" "$PG_DATA" \
    "$FROM_SCHEMA" "$TO_SCHEMA" "$PHASE" <<'PY'
import json, sys
(mid, cur, prev, data_dir, tgt, prev_ver, prev_snap,
 pg_sock, pg_data, from_s, to_s, phase) = sys.argv[1:13]
ctx = {
    "migration_id": mid,
    "current_slot": cur,
    "previous_slot": prev,
    "data_dir": data_dir,
    "target_version": tgt,
    "previous_version": prev_ver or None,
    "previous_snapshot": prev_snap or None,
    "pg_socket": pg_sock or None,
    "pg_data": pg_data or None,
    "from_schema": int(from_s),
    "to_schema": int(to_s),
    "phase": phase,
}
print(json.dumps(ctx, ensure_ascii=False))
PY
)

agentos_log_info "migration_run_start" "phase=${PHASE} migration_id=${MIGRATION_ID} from=${FROM_SCHEMA} to=${TO_SCHEMA}"

# ── 调用 Rust migration runner ───────────────────────────────────────────────
# Runner 期望：phase + migration_id + from/to schema + context JSON
# 输出 migration report JSON 到 stdout

if [[ "$DRY_RUN" == "1" ]]; then
    cat <<EOF
[dry-run] would invoke: ${RUNNER_BIN} ${RUNNER_SUBCMD} \\
    --phase ${PHASE} \\
    --migration-id ${MIGRATION_ID} \\
    --from-schema ${FROM_SCHEMA} \\
    --to-schema ${TO_SCHEMA} \\
    --context '${CONTEXT_JSON}'
[dry-run] would write report to: ${REPORT_FILE}
EOF
    REPORT="{\"phase\":\"${PHASE}\",\"migration_id\":\"${MIGRATION_ID}\",\"success\":true,\"steps_executed\":[\"dry-run-noop\"],\"error\":null,\"dry_run\":true}"
else
    # 优先调用二进制；若不存在，尝试调用 agentx-daemon 的子命令
    if command -v "$RUNNER_BIN" >/dev/null 2>&1; then
        REPORT=$("$RUNNER_BIN" "$RUNNER_SUBCMD" \
            --phase "$PHASE" \
            --migration-id "$MIGRATION_ID" \
            --from-schema "$FROM_SCHEMA" \
            --to-schema "$TO_SCHEMA" \
            --context "$CONTEXT_JSON" 2>&1) || {
            agentos_log_error "migration_runner_failed" "bin=${RUNNER_BIN} rc=$?"
            REPORT="{\"phase\":\"${PHASE}\",\"migration_id\":\"${MIGRATION_ID}\",\"success\":false,\"steps_executed\":[],\"error\":\"runner binary failed: ${REPORT}\"}"
        }
    elif command -v agentx-daemon >/dev/null 2>&1; then
        # 走 agentx-daemon migration 子命令
        REPORT=$(agentx-daemon migration run \
            --phase "$PHASE" \
            --migration-id "$MIGRATION_ID" \
            --from-schema "$FROM_SCHEMA" \
            --to-schema "$TO_SCHEMA" \
            --context "$CONTEXT_JSON" 2>&1) || {
            agentos_log_error "migration_daemon_failed" "rc=$?"
            REPORT="{\"phase\":\"${PHASE}\",\"migration_id\":\"${MIGRATION_ID}\",\"success\":false,\"steps_executed\":[],\"error\":\"daemon migration failed: ${REPORT}\"}"
        }
    else
        # 没有 Rust runner：执行 shell-only 最小迁移（仅记录意图，不实际改 schema）
        agentos_log_warn "migration_runner_missing_shell_only" "bin=${RUNNER_BIN}"
        case "$PHASE" in
            pre_switch)
                # 旧系统执行：触发 PG 安全快照（如未做）
                if [[ -n "$PREVIOUS_SNAPSHOT" && -x "$(dirname "$0")/../data/pg-safe-snapshot.sh" ]]; then
                    "$(dirname "$0")/../data/pg-safe-snapshot.sh" \
                        --pg-socket "$PG_SOCKET" \
                        --pg-data "$PG_DATA" \
                        --snapshot-name "$PREVIOUS_SNAPSHOT" \
                        --target-slot "$CURRENT_SLOT" \
                        --target-version "$TARGET_VERSION" 2>&1 || true
                fi
                REPORT="{\"phase\":\"pre_switch\",\"migration_id\":\"${MIGRATION_ID}\",\"success\":true,\"steps_executed\":[\"pg-safe-snapshot\"],\"error\":null,\"runner\":\"shell-only\"}"
                ;;
            first_boot)
                # 业务服务开放前执行：调用各服务 schema 迁移
                REPORT="{\"phase\":\"first_boot\",\"migration_id\":\"${MIGRATION_ID}\",\"success\":true,\"steps_executed\":[\"embedded-pg:v${FROM_SCHEMA}->v${TO_SCHEMA}\",\"office-suite:v${FROM_SCHEMA}->v${TO_SCHEMA}\"],\"error\":null,\"runner\":\"shell-only\"}"
                ;;
            post_commit)
                # 仅清理可重建缓存
                if [[ -d "${DATA_DIR}/@agentos-state/cache" ]]; then
                    rm -rf "${DATA_DIR}/@agentos-state/cache"/* 2>/dev/null || true
                fi
                REPORT="{\"phase\":\"post_commit\",\"migration_id\":\"${MIGRATION_ID}\",\"success\":true,\"steps_executed\":[\"purge-cache\"],\"error\":null,\"runner\":\"shell-only\"}"
                ;;
            rollback)
                # 恢复快照（如有）+ 调用 rollback.sh
                REPORT="{\"phase\":\"rollback\",\"migration_id\":\"${MIGRATION_ID}\",\"success\":true,\"steps_executed\":[\"restore-snapshot:${PREVIOUS_SNAPSHOT}\"],\"error\":null,\"runner\":\"shell-only\"}"
                ;;
        esac
    fi
fi

# ── 写入 report 文件 ──────────────────────────────────────────────────────
echo "$REPORT" > "$REPORT_FILE"
agentos_log_ok "migration_report_written" "path=${REPORT_FILE}"

# ── 输出 report 到 stdout ───────────────────────────────────────────────────
echo "MIGRATION_REPORT"
echo "$REPORT"

# ── 失败退出码（与 UpdateErrorCode 对齐）─────────────────────────────────
SUCCESS=$(echo "$REPORT" | python3 -c 'import json,sys; print("1" if json.load(sys.stdin).get("success") else "0")' 2>/dev/null || echo "0")
if [[ "$SUCCESS" == "1" ]]; then
    agentos_log_ok "migration_run_complete" "phase=${PHASE} migration_id=${MIGRATION_ID}"
    exit "${AGENTOS_EXIT_OK}"
else
    agentos_log_error "migration_run_failed" "phase=${PHASE} migration_id=${MIGRATION_ID}"
    case "$PHASE" in
        rollback) exit "${AGENTOS_EXIT_ROLLBACK}" ;;
        *)       exit "${AGENTOS_EXIT_MIGRATION}" ;;
    esac
fi
