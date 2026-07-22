#!/usr/bin/env bash
# AgentOS X — 故障注入 21.14: PG checkpoint / 数据迁移失败
# SubTask 21.14: 模拟 PostgreSQL checkpoint 或 data migration 失败，验证数据层门禁
#
# 六维期望（此场景）：
#   1. final_slot       = A（迁移失败，回滚）
#   2. system_version   = unchanged
#   3. data_version     = unchanged（迁移未提交，data_version 不前进）
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_PG_CHECKPOINT（701）/ MIGRATION（700）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.14"
FAILURE_MODE="pg-checkpoint"
PG_DATA_DIR=""

usage() {
    cat >&2 <<USAGE
Usage: 21.14-pg-checkpoint-migration-failure.sh [--pg-data-dir <path>] \\
  [--failure-mode pg-checkpoint|migration-schema] [--work-dir <dir>] [--dry-run]

Optional (live test):
  --pg-data-dir    PostgreSQL data directory (default: /data/@postgres)
  --failure-mode   pg-checkpoint      → PG_CHECKPOINT (701, CHECKPOINT command fail)
                   migration-schema   → MIGRATION (700, schema migration apply fail)
  --work-dir       isolated work directory
  --dry-run        print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --pg-data-dir)   PG_DATA_DIR="$2"; shift 2;;
        --failure-mode)  FAILURE_MODE="$2"; shift 2;;
        --work-dir)      WORK="$2"; shift 2;;
        --dry-run)       DRY_RUN=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_14_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="A"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_PG_CHECKPOINT"
case "${FAILURE_MODE}" in
    pg-checkpoint)    EXP_ERROR_CODE="AGENTOS_EXIT_PG_CHECKPOINT";;
    migration-schema) EXP_ERROR_CODE="AGENTOS_EXIT_MIGRATION";;
    *)
        agentos_log_error "fi_21_14_arg" "invalid --failure-mode: ${FAILURE_MODE}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
        ;;
esac
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_14() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: simulate ${FAILURE_MODE} failure on PG data ${PG_DATA_DIR:-<default>}, expect migration abort → rollback"
        return 0
    fi

    PG_DATA_DIR="${PG_DATA_DIR:-/data/@postgres}"

    case "${FAILURE_MODE}" in
        pg-checkpoint)
            # 模拟：在迁移过程中 kill postgres 进程（CHECKPOINT 失败）
            cat > "${WORK}/inject-pg-checkpoint-fail.sh" <<'INJECT'
#!/usr/bin/env bash
# 模拟：在 agentos-migrate.service 调用 PG CHECKPOINT 时 SIGKILL postgres
set -euo pipefail
pkill -9 -u postgres 2>/dev/null || true
echo "[fi_21_14] killed postgres processes (expected CHECKPOINT fail)"
INJECT
            chmod +x "${WORK}/inject-pg-checkpoint-fail.sh"
            agentos_log_ok "fi_21_14" "pg-checkpoint injector written: ${WORK}/inject-pg-checkpoint-fail.sh"
            ;;
        migration-schema)
            # 模拟：在 schema migration SQL 中植入语法错误
            cat > "${WORK}/broken-migration.sql" <<'SQL'
-- 故意植入语法错误，触发 migration 失败
CREATE TABLE agentos_fault_injection_test (
    id SERIAL PRIMARY KEY,
    -- 故意语法错误：缺少列类型
    broken_column
);
SQL
            agentos_log_ok "fi_21_14" "broken migration SQL written: ${WORK}/broken-migration.sql"
            ;;
    esac

    agentos_log_info "fi_21_14" \
        "expected: migration aborts → data_version unchanged → slot B marked bad → rollback to A"
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} mode=${FAILURE_MODE}"

inject_fault_21_14

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
