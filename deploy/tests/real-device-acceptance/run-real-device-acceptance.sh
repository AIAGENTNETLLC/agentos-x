#!/usr/bin/env bash
# AgentOS X — 真机验收 Orchestrator（shell 池脚本）
#
# Task 22: 编排真机公开 OTA 验收完整流程：
#   1. preflight-real-device.sh  — 设备就绪检查
#   2. test-desktop-real-device.sh  或  test-server-real-device.sh  — 主验收
#   3. restore-baseline.sh  — 恢复基线
#
# 用法：
#   run-real-device-acceptance.sh --edition desktop|server \\
#     --channel-url <url> --ed25519-pubkey <pub.pem> --rauc-trust-store <dir> \\
#     [--target-version <ver>] [--work-dir <dir>] [--dry-run] [--skip-restore]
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
EDITION=""
CHANNEL_URL=""
ED25519_PUBKEY=""
RAUC_TRUST_STORE=""
TARGET_VERSION=""
SKIP_RESTORE="false"
AGENTX_PORT="18080"
SCRIPT_DIR="$(dirname "$0")"

usage() {
    cat >&2 <<USAGE
Usage: run-real-device-acceptance.sh --edition desktop|server \\
  --channel-url <url> --ed25519-pubkey <pub.pem> --rauc-trust-store <dir> \\
  [--target-version <ver>] [--agentx-port <port>] \\
  [--work-dir <dir>] [--dry-run] [--skip-restore]

Required:
  --edition             desktop | server
  --channel-url         public channel manifest URL
  --ed25519-pubkey      Ed25519 public key PEM (production)
  --rauc-trust-store    RAUC X.509 trust store directory

Optional:
  --target-version      expected target version
  --agentx-port         agentx HTTP API port (server edition, default: 18080)
  --work-dir            work directory
  --dry-run             print orchestration steps without touching hardware
  --skip-restore        skip restore-baseline.sh step (keep test artifacts)
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --edition)           EDITION="$2"; shift 2;;
        --channel-url)       CHANNEL_URL="$2"; shift 2;;
        --ed25519-pubkey)    ED25519_PUBKEY="$2"; shift 2;;
        --rauc-trust-store)  RAUC_TRUST_STORE="$2"; shift 2;;
        --target-version)    TARGET_VERSION="$2"; shift 2;;
        --agentx-port)       AGENTX_PORT="$2"; shift 2;;
        --work-dir)          WORK="$2"; shift 2;;
        --dry-run)           DRY_RUN=1; shift;;
        --skip-restore)      SKIP_RESTORE="true"; shift;;
        -h|--help)           usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "rda_run_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

[[ -n "${EDITION}" ]] || { agentos_log_error "rda_run_arg" "--edition required"; usage; exit "${AGENTOS_EXIT_UNKNOWN}"; }
case "${EDITION}" in
    desktop|server) ;;
    *) agentos_log_error "rda_run_arg" "edition must be desktop|server"; exit "${AGENTOS_EXIT_UNKNOWN}";;
esac

WORK="${WORK:-${TMPDIR:-/tmp}/agentos-rda-$$}"
mkdir -p "${WORK}"

PHASE_RESULTS=()
record_phase() {
    local phase="$1" status="$2" exit_code="$3" detail="${4:-}"
    PHASE_RESULTS+=("{\"phase\":\"${phase}\",\"status\":\"${status}\",\"exit_code\":${exit_code},\"detail\":\"${detail}\"}")
    agentos_log_info "rda_run_phase" "phase=${phase} status=${status} exit=${exit_code} detail=${detail}"
}

agentos_log_info "rda_run_start" \
    "edition=${EDITION} channel=${CHANNEL_URL:-none} dry_run=${DRY_RUN} skip_restore=${SKIP_RESTORE}"

# ── 阶段 1：preflight ─────────────────────────────────────────────────────────
run_preflight() {
    agentos_log_info "rda_run_preflight" "starting preflight-real-device.sh"
    local preflight_report="${WORK}/preflight-report.json"
    local preflight_args=(
        --edition "${EDITION}"
        --work-dir "${WORK}"
        --report "${preflight_report}"
    )
    [[ "${DRY_RUN}" -eq 1 ]] && preflight_args+=(--dry-run)

    if bash "${SCRIPT_DIR}/preflight-real-device.sh" "${preflight_args[@]}" 2>&1; then
        record_phase "preflight" "pass" 0 "report=${preflight_report}"
        return 0
    else
        local rc=$?
        record_phase "preflight" "fail" "${rc}" "preflight failed (rc=${rc})"
        return 1
    fi
}

# ── 阶段 2：主验收（desktop 或 server）──────────────────────────────────────────
run_acceptance() {
    local test_script
    case "${EDITION}" in
        desktop) test_script="test-desktop-real-device.sh";;
        server)  test_script="test-server-real-device.sh";;
    esac

    agentos_log_info "rda_run_acceptance" "starting ${test_script}"
    local acceptance_report="${WORK}/${EDITION}-acceptance-report.json"
    local acceptance_args=(
        --channel-url "${CHANNEL_URL}"
        --ed25519-pubkey "${ED25519_PUBKEY}"
        --rauc-trust-store "${RAUC_TRUST_STORE}"
        --work-dir "${WORK}"
        --report "${acceptance_report}"
    )
    [[ -n "${TARGET_VERSION}" ]] && acceptance_args+=(--target-version "${TARGET_VERSION}")
    [[ "${EDITION}" == "server" ]] && acceptance_args+=(--agentx-port "${AGENTX_PORT}")
    [[ "${DRY_RUN}" -eq 1 ]] && acceptance_args+=(--dry-run)

    if bash "${SCRIPT_DIR}/${test_script}" "${acceptance_args[@]}" 2>&1; then
        record_phase "acceptance_${EDITION}" "pass" 0 "report=${acceptance_report}"
        return 0
    else
        local rc=$?
        record_phase "acceptance_${EDITION}" "fail" "${rc}" "${test_script} failed (rc=${rc})"
        return 1
    fi
}

# ── 阶段 3：恢复基线 ──────────────────────────────────────────────────────────
run_restore() {
    if [[ "${SKIP_RESTORE}" == "true" ]]; then
        record_phase "restore" "skipped" 0 "--skip-restore"
        return 0
    fi
    agentos_log_info "rda_run_restore" "starting restore-baseline.sh"
    local restore_report="${WORK}/restore-baseline-report.json"
    local restore_args=(
        --work-dir "${WORK}"
        --report "${restore_report}"
    )
    [[ "${DRY_RUN}" -eq 1 ]] && restore_args+=(--dry-run)

    if bash "${SCRIPT_DIR}/restore-baseline.sh" "${restore_args[@]}" 2>&1; then
        record_phase "restore" "pass" 0 "report=${restore_report}"
        return 0
    else
        local rc=$?
        record_phase "restore" "fail" "${rc}" "restore failed (rc=${rc})"
        return 1
    fi
}

# ── 生成汇总报告 ──────────────────────────────────────────────────────────────
generate_summary() {
    local summary="${WORK}/acceptance-summary.json"
    python3 - "${summary}" "${EDITION}" "${DRY_RUN}" "${SKIP_RESTORE}" "${PHASE_RESULTS[@]}" <<'PY'
import json, sys
out, edition, dry, skip_restore = sys.argv[1:5]
phases_json = sys.argv[5:]
phases = [json.loads(p) for p in phases_json]
report = {
    "schema": "agentos.real_device_acceptance_summary/v1",
    "edition": edition,
    "dry_run": dry == "1",
    "skip_restore": skip_restore == "true",
    "phases": phases,
    "overall_pass": all(p.get("status") in ("pass", "skipped") for p in phases),
}
with open(out, "w") as f:
    json.dump(report, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY
}

# ── 执行编排 ──────────────────────────────────────────────────────────────────
# preflight 失败 → 中止
if ! run_preflight; then
    agentos_log_error "rda_run_abort" "preflight failed; aborting acceptance test"
    generate_summary
    exit "${AGENTOS_EXIT_HARDWARE}"
fi

# 主验收失败 → 仍执行 restore（清理），但标记失败
ACCEPTANCE_OK=0
if ! run_acceptance; then
    ACCEPTANCE_OK=1
fi

# restore（除非 --skip-restore）
run_restore || true

generate_summary

agentos_log_ok "rda_run_complete" "edition=${EDITION} phases=${#PHASE_RESULTS[@]}"

if [[ "${ACCEPTANCE_OK}" -ne 0 ]]; then
    exit "${AGENTOS_EXIT_HEALTH_GATE}"
fi

exit "${AGENTOS_EXIT_OK}"
