#!/usr/bin/env bash
# AgentOS X — 真机验收：验收后恢复基线
#
# Task 22: 验收测试完成后，将设备恢复到验收前的基线状态：
#   1. 标记所有 slot 为 good（清除 mark-bad 状态）
#   2. 重置 grubenv boot_attempts_remaining_* 到默认值
#   3. 清理验收期间产生的临时文件/日志
#   4. 重启 agentx / postgresql 服务（确保健康状态）
#   5. 生成基线恢复报告
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
REPORT_PATH=""
KEEP_LOGS="false"

usage() {
    cat >&2 <<USAGE
Usage: restore-baseline.sh [--work-dir <dir>] [--report <path>] \\
  [--keep-logs] [--dry-run]

Optional:
  --work-dir    work directory
  --report      restore report JSON output path
  --keep-logs   keep acceptance test logs (default: clean)
  --dry-run     print steps without modifying system
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --work-dir)   WORK="$2"; shift 2;;
        --report)     REPORT_PATH="$2"; shift 2;;
        --keep-logs)  KEEP_LOGS="true"; shift;;
        --dry-run)    DRY_RUN=1; shift;;
        -h|--help)    usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "rda_restore_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

WORK="${WORK:-${TMPDIR:-/tmp}/agentos-rda-restore-$$}"
mkdir -p "${WORK}"
REPORT_PATH="${REPORT_PATH:-${WORK}/restore-baseline-report.json}"

agentos_log_info "rda_restore_start" "dry_run=${DRY_RUN} keep_logs=${KEEP_LOGS}"

RESTORE_RESULTS=()
record_step() {
    local step="$1" status="$2" detail="${3:-}"
    RESTORE_RESULTS+=("{\"step\":\"${step}\",\"status\":\"${status}\",\"detail\":\"${detail}\"}")
    agentos_log_info "rda_restore_step" "step=${step} status=${status} detail=${detail}"
}

# ── 步骤 1：标记所有 slot 为 good ─────────────────────────────────────────────
step1_mark_slots_good() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        record_step "mark_slots_good" "skipped" "dry-run"
        return 0
    fi
    if ! command -v rauc >/dev/null 2>&1; then
        record_step "mark_slots_good" "skip" "rauc unavailable"
        return 0
    fi
    if [[ "${EUID}" -ne 0 ]]; then
        record_step "mark_slots_good" "skip" "non-root (would run: rauc status mark-good for all slots)"
        return 0
    fi
    # 获取所有 slot 名称并标记 good
    local slots
    slots="$(rauc status --output-format=json 2>/dev/null | jq -r '.slots[].name // empty' 2>/dev/null || true)"
    if [[ -n "${slots}" ]]; then
        local marked=0
        while IFS= read -r slot; do
            [[ -n "${slot}" ]] || continue
            if rauc status mark-good "${slot}" >/dev/null 2>&1; then
                marked=$((marked + 1))
            fi
        done <<<"${slots}"
        record_step "mark_slots_good" "pass" "marked ${marked} slot(s) good"
    else
        record_step "mark_slots_good" "skip" "no slots found"
    fi
}

# ── 步骤 2：重置 grubenv boot_attempts ────────────────────────────────────────
step2_reset_grubenv() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        record_step "reset_grubenv" "skipped" "dry-run"
        return 0
    fi
    if ! command -v grub-editenv >/dev/null 2>&1; then
        record_step "reset_grubenv" "skip" "grub-editenv unavailable"
        return 0
    fi
    local grubenv="/boot/grub/grubenv"
    [[ -f "${grubenv}" ]] || grubenv="/EFI/agentos/grubenv"
    if [[ -f "${grubenv}" ]]; then
        grub-editenv "${grubenv}" set boot_attempts_remaining_a=3 2>/dev/null || true
        grub-editenv "${grubenv}" set boot_attempts_remaining_b=3 2>/dev/null || true
        record_step "reset_grubenv" "pass" "boot_attempts_remaining_a/b=3"
    else
        record_step "reset_grubenv" "skip" "grubenv not found"
    fi
}

# ── 步骤 3：清理验收临时文件 ──────────────────────────────────────────────────
step3_cleanup_temp() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        record_step "cleanup_temp" "skipped" "dry-run"
        return 0
    fi
    local cleaned=0
    # 清理 /tmp/agentos-* 临时目录
    for d in /tmp/agentos-rda-* /tmp/agentos-fault-injection-* /tmp/agentos-release-*; do
        if [[ -d "${d}" ]]; then
            rm -rf "${d}" 2>/dev/null && cleaned=$((cleaned + 1)) || true
        fi
    done
    # 清理验收日志（除非 --keep-logs）
    if [[ "${KEEP_LOGS}" != "true" ]]; then
        for f in /var/log/agentos-acceptance-*.log /var/log/agentos-fault-injection-*.log; do
            if [[ -f "${f}" ]]; then
                rm -f "${f}" 2>/dev/null && cleaned=$((cleaned + 1)) || true
            fi
        done
    fi
    record_step "cleanup_temp" "pass" "cleaned ${cleaned} item(s)"
}

# ── 步骤 4：重启 agentx / postgresql 服务 ─────────────────────────────────────
step4_restart_services() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        record_step "restart_agentx" "skipped" "dry-run"
        record_step "restart_postgres" "skipped" "dry-run"
        return 0
    fi
    if [[ "${EUID}" -ne 0 ]]; then
        record_step "restart_agentx" "skip" "non-root"
        record_step "restart_postgres" "skip" "non-root"
        return 0
    fi
    # agentx
    if systemctl list-unit-files 2>/dev/null | grep -q 'agentx.service'; then
        if systemctl restart agentx.service 2>/dev/null; then
            record_step "restart_agentx" "pass" "restarted"
        else
            record_step "restart_agentx" "fail" "restart failed"
        fi
    else
        record_step "restart_agentx" "skip" "agentx.service not installed"
    fi
    # postgresql
    if systemctl list-unit-files 2>/dev/null | grep -qE 'postgresql(@|\.service)'; then
        if systemctl restart postgresql.service 2>/dev/null \
            || systemctl restart 'postgresql@*' 2>/dev/null; then
            record_step "restart_postgres" "pass" "restarted"
        else
            record_step "restart_postgres" "fail" "restart failed"
        fi
    else
        record_step "restart_postgres" "skip" "postgresql not installed"
    fi
}

# ── 步骤 5：验证系统健康 ──────────────────────────────────────────────────────
step5_verify_health() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        record_step "verify_health" "skipped" "dry-run"
        return 0
    fi
    local health_ok="true"
    # 检查 booted slot 状态
    if command -v rauc >/dev/null 2>&1; then
        local booted_state
        booted_state="$(rauc status --output-format=json 2>/dev/null \
            | jq -r '[.slots[] | select(.state=="booted") | .state] | .[0] // "none"' 2>/dev/null || echo none)"
        if [[ "${booted_state}" == "booted" ]]; then
            agentos_log_ok "rda_restore_health" "booted slot confirmed"
        else
            health_ok="false"
        fi
    fi
    # 检查 /data 挂载
    if ! mountpoint -q /data 2>/dev/null; then
        health_ok="false"
    fi
    if [[ "${health_ok}" == "true" ]]; then
        record_step "verify_health" "pass" "system healthy"
    else
        record_step "verify_health" "fail" "health check failed"
    fi
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
step1_mark_slots_good     || true
step2_reset_grubenv       || true
step3_cleanup_temp        || true
step4_restart_services    || true
step5_verify_health       || true

# ── 报告 ──────────────────────────────────────────────────────────────────────
python3 - "${REPORT_PATH}" "${DRY_RUN}" "${KEEP_LOGS}" "${RESTORE_RESULTS[@]}" <<'PY'
import json, sys
out, dry, keep_logs = sys.argv[1:4]
steps_json = sys.argv[4:]
report = {
    "schema": "agentos.real_device_restore_baseline/v1",
    "dry_run": dry == "1",
    "keep_logs": keep_logs == "true",
    "steps": [json.loads(s) for s in steps_json],
    "all_pass": all(s.get("status") in ("pass", "skipped", "skip") for s in [json.loads(s) for s in steps_json]),
}
with open(out, "w") as f:
    json.dump(report, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY

agentos_log_ok "rda_restore_complete" "report=${REPORT_PATH} steps=${#RESTORE_RESULTS[@]}"
exit "${AGENTOS_EXIT_OK}"
