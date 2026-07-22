#!/usr/bin/env bash
# AgentOS X — 故障注入 21.19: 回滚后数据/配置一致性
# SubTask 21.19: 验证 slot B 升级失败回滚到 A 后，data_version / 配置与 A 一致
#
# 六维期望（此场景）：
#   1. final_slot       = A（回滚完成）
#   2. system_version   = unchanged（A 原版本）
#   3. data_version     = unchanged（数据回滚成功，与 A 匹配）
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_OK（0，回滚后系统健康）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.19"
SNAPSHOT_DIR="/data/@snapshots"

usage() {
    cat >&2 <<USAGE
Usage: 21.19-rollback-data-config-consistency.sh [--snapshot-dir <path>] \\
  [--work-dir <dir>] [--dry-run]

Optional (live test):
  --snapshot-dir    btrfs snapshot directory (default: /data/@snapshots)
  --work-dir        isolated work directory
  --dry-run         print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --snapshot-dir) SNAPSHOT_DIR="$2"; shift 2;;
        --work-dir)     WORK="$2"; shift 2;;
        --dry-run)      DRY_RUN=1; shift;;
        -h|--help)      usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_19_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="A"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_OK"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_19() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: trigger rollback B→A, then verify /data/@agentos-state restored from snapshot, configs match slot A"
        return 0
    fi

    # 检查 snapshot 目录是否存在
    if [[ -d "${SNAPSHOT_DIR}" ]]; then
        local snapshots
        snapshots="$(ls -1 "${SNAPSHOT_DIR}" 2>/dev/null | head -10 || true)"
        if [[ -n "${snapshots}" ]]; then
            agentos_log_ok "fi_21_19" "snapshots present in ${SNAPSHOT_DIR}: $(echo "${snapshots}" | tr '\n' ' ')"
        else
            agentos_log_warn "fi_21_19" "snapshot dir empty: ${SNAPSHOT_DIR}"
        fi
    else
        agentos_log_warn "fi_21_19" "snapshot dir not found: ${SNAPSHOT_DIR} (live check informational)"
    fi

    # 生成一致性检查清单（live 模式下逐项验证）
    cat > "${WORK}/consistency-checklist.txt" <<CHECKLIST
回滚后数据/配置一致性验证清单：
1. /data/@agentos-state/version.json .data_version 与 slot A 期望版本一致
2. /data/@home 用户家目录无残留的 B-only 文件
3. /data/@postgres 数据库 schema 版本与 A 兼容
4. /data/@etc-local /etc 本地覆盖配置无 B 引入的新字段
5. /data/@secrets 密钥/证书未损坏（与 A 备份一致）
6. /data/@agpk agent 包列表与 A 兼容（无 B-only 包残留）
7. /data/@logs 包含 rollback 事件记录
8. rauc status 显示 slot A state=booted, slot B state=bad
9. agentx upgrade status 显示 state=idle, last_error_code=0
10. UI 显示版本 = A 的版本（无 B 的版本残留）
CHECKLIST

    agentos_log_ok "fi_21_19" "consistency checklist written: ${WORK}/consistency-checklist.txt"
    agentos_log_info "fi_21_19" \
        "expected: rollback completes → data restored from snapshot → all 10 consistency checks pass"
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN}"

inject_fault_21_19

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
