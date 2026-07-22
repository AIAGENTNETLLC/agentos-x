#!/usr/bin/env bash
# AgentOS X — 故障注入 21.15: agentx API 健康检查失败
# SubTask 21.15: 模拟 agentx HTTP API 健康检查失败，验证 health_gate 健康门禁
#
# 六维期望（此场景）：
#   1. final_slot       = A
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_AGENTX_HEALTH（801）/ HEALTH_GATE（800）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.15"
AGENTX_PORT="18080"
FAILURE_MODE="http-503"

usage() {
    cat >&2 <<USAGE
Usage: 21.15-agentx-api-health-failure.sh [--agentx-port <port>] \\
  [--failure-mode http-503|timeout|connection-refused] [--work-dir <dir>] [--dry-run]

Optional (live test):
  --agentx-port    agentx HTTP API port (default: 18080)
  --failure-mode   http-503            → AGENTX_HEALTH (801, returns 503)
                   timeout             → AGENTX_HEALTH (801, hangs > deadline)
                   connection-refused  → AGENTX_HEALTH (801, port closed)
  --work-dir       isolated work directory
  --dry-run        print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --agentx-port)   AGENTX_PORT="$2"; shift 2;;
        --failure-mode)  FAILURE_MODE="$2"; shift 2;;
        --work-dir)      WORK="$2"; shift 2;;
        --dry-run)       DRY_RUN=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_15_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="A"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_AGENTX_HEALTH"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_15() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: simulate agentx API ${FAILURE_MODE} on port ${AGENTX_PORT}, expect health_gate fail → rollback"
        return 0
    fi

    # 生成 systemd drop-in（让 agentx 服务返回错误响应）
    case "${FAILURE_MODE}" in
        http-503)
            # 用 iptables 重定向到返回 503 的 mock 服务
            cat > "${WORK}/mock-agentx-503.py" <<'PY'
#!/usr/bin/env python3
import http.server, socketserver
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(503)
        self.end_headers()
        self.wfile.write(b'{"status":"unhealthy","fault_injected":true}')
    def log_message(self, *a): pass
with socketserver.TCPServer(("0.0.0.0", int(__import__('os').environ.get('MOCK_PORT', '18081'))), H) as s:
    s.serve_forever()
PY
            chmod +x "${WORK}/mock-agentx-503.py"
            agentos_log_ok "fi_21_15" "mock 503 server script: ${WORK}/mock-agentx-503.py"
            ;;
        timeout)
            # 用 iptables DROP 模拟超时
            if [[ "${EUID}" -eq 0 ]] && command -v iptables >/dev/null 2>&1; then
                cat > "${WORK}/inject-timeout.sh" <<'INJECT'
#!/usr/bin/env bash
set -euo pipefail
iptables -I OUTPUT -p tcp --dport "${AGENTX_PORT}" -j DROP
echo "[fi_21_15] iptables DROP on port ${AGENTX_PORT} (expected health check timeout)"
INJECT
                chmod +x "${WORK}/inject-timeout.sh"
                agentos_log_ok "fi_21_15" "timeout injector: ${WORK}/inject-timeout.sh"
            else
                agentos_log_warn "fi_21_15" "non-root or no iptables; timeout injector template written"
                echo "iptables -I OUTPUT -p tcp --dport ${AGENTX_PORT} -j DROP" > "${WORK}/inject-timeout.sh"
            fi
            ;;
        connection-refused)
            # 杀掉 agentx 进程
            cat > "${WORK}/inject-conn-refused.sh" <<'INJECT'
#!/usr/bin/env bash
set -euo pipefail
systemctl stop agentx.service 2>/dev/null || true
pkill -f 'agentx serve' 2>/dev/null || true
echo "[fi_21_15] stopped agentx (expected connection refused on port ${AGENTX_PORT})"
INJECT
            chmod +x "${WORK}/inject-conn-refused.sh"
            agentos_log_ok "fi_21_15" "connection-refused injector: ${WORK}/inject-conn-refused.sh"
            ;;
    esac

    agentos_log_info "fi_21_15" \
        "expected: health_gate detects agentx unhealthy → mark slot B bad → rollback to A"
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} mode=${FAILURE_MODE}"

inject_fault_21_15

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
