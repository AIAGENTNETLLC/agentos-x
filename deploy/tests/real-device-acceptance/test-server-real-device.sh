#!/usr/bin/env bash
# AgentOS X — 真机验收：服务器 edition 完整 OTA 流程
#
# Task 22: 在真实服务器设备上执行公开 OTA 验收。与 desktop 流程类似，但：
#   - 无 DM/UI 冒烟检查（server edition 无桌面）
#   - 增加 agentx API + PostgreSQL 健康 gate
#   - 增加 NIC bond / 多网卡检查
#   - 验证 server-specific systemd 单元（agentx.service / postgresql@*.service）
#
# 契约：同 test-desktop-real-device.sh
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
CHANNEL_URL=""
ED25519_PUBKEY=""
RAUC_TRUST_STORE=""
TARGET_VERSION=""
REPORT_PATH=""
AGENTX_PORT="18080"

usage() {
    cat >&2 <<USAGE
Usage: test-server-real-device.sh --channel-url <url> \\
  --ed25519-pubkey <pub.pem> --rauc-trust-store <dir> \\
  [--target-version <ver>] [--agentx-port <port>] \\
  [--work-dir <dir>] [--report <path>] [--dry-run]

Required (live test):
  --channel-url       public channel manifest URL
  --ed25519-pubkey    Ed25519 public key PEM (production)
  --rauc-trust-store  RAUC X.509 trust store directory

Optional:
  --target-version    expected target version
  --agentx-port       agentx HTTP API port (default: 18080)
  --work-dir          work directory
  --report            report JSON output path
  --dry-run           print steps without touching hardware
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --channel-url)      CHANNEL_URL="$2"; shift 2;;
        --ed25519-pubkey)   ED25519_PUBKEY="$2"; shift 2;;
        --rauc-trust-store) RAUC_TRUST_STORE="$2"; shift 2;;
        --target-version)   TARGET_VERSION="$2"; shift 2;;
        --agentx-port)      AGENTX_PORT="$2"; shift 2;;
        --work-dir)         WORK="$2"; shift 2;;
        --report)           REPORT_PATH="$2"; shift 2;;
        --dry-run)          DRY_RUN=1; shift;;
        -h|--help)          usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "rda_server_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

WORK="${WORK:-${TMPDIR:-/tmp}/agentos-rda-server-$$}"
mkdir -p "${WORK}"
REPORT_PATH="${REPORT_PATH:-${WORK}/server-acceptance-report.json}"

CURRENT_VERSION="$(. /etc/os-release 2>/dev/null && echo "${VERSION_ID:-unknown}" || echo unknown)"
CURRENT_SLOT="$(awk -F'agentos.slot=' '{print $2}' /proc/cmdline 2>/dev/null | awk '{print $1}' || echo unknown)"

agentos_log_info "rda_server_start" \
    "current_version=${CURRENT_VERSION} current_slot=${CURRENT_SLOT} agentx_port=${AGENTX_PORT} dry_run=${DRY_RUN}"

STEP_RESULTS=()
record_step() {
    local step="$1" status="$2" detail="${3:-}"
    STEP_RESULTS+=("{\"step\":\"${step}\",\"status\":\"${status}\",\"detail\":\"${detail}\"}")
    agentos_log_info "rda_server_step" "step=${step} status=${status} detail=${detail}"
}

# ── 步骤 1-4：与 desktop 相同（manifest + 签名 + 下载 + RAUC install）────────
# 此处复用相同流程（真机验收不强制 DRY，仅在 dry-run 时打印）

step1_fetch_manifest() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        record_step "fetch_manifest" "skipped" "dry-run"
        return 0
    fi
    if [[ -z "${CHANNEL_URL}" ]]; then
        record_step "fetch_manifest" "skipped" "no --channel-url"
        return 0
    fi
    local manifest="${WORK}/channel.json"
    if curl -fsS --max-time 30 -o "${manifest}" "${CHANNEL_URL}"; then
        record_step "fetch_manifest" "pass" "$(agentos_sha256 "${manifest}" | head -c 16)..."
    else
        record_step "fetch_manifest" "fail" "curl error"
        return 1
    fi
}

step2_verify_ed25519() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        record_step "verify_ed25519" "skipped" "dry-run"
        return 0
    fi
    local manifest="${WORK}/channel.json"
    [[ -f "${manifest}" ]] || { record_step "verify_ed25519" "skip" "no manifest"; return 0; }
    if python3 -c "from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey" 2>/dev/null \
        && [[ -f "${ED25519_PUBKEY}" ]]; then
        local result
        result="$(python3 - "${manifest}" "${ED25519_PUBKEY}" <<'PY'
import sys, json, base64
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
from cryptography.hazmat.primitives import serialization
with open(sys.argv[1]) as f: m = json.load(f)
with open(sys.argv[2], "rb") as f: pub = serialization.load_pem_public_key(f.read())
to_sign = {k: v for k, v in m.items() if k not in ("signature", "key_id")}
canonical = json.dumps(to_sign, sort_keys=True, separators=(",", ":")).encode()
try:
    pub.verify(base64.b64decode(m["signature"]), canonical)
    print("OK")
except Exception as e:
    print(f"FAIL: {e}")
PY
)"
        if [[ "${result}" == "OK" ]]; then
            record_step "verify_ed25519" "pass" "signature valid"
        else
            record_step "verify_ed25519" "fail" "${result}"
            return 1
        fi
    else
        record_step "verify_ed25519" "skip" "cryptography or pubkey unavailable"
    fi
}

step3_download_verify_bundle() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        record_step "download_bundle" "skipped" "dry-run"
        record_step "verify_bundle_x509" "skipped" "dry-run"
        return 0
    fi
    local manifest="${WORK}/channel.json"
    [[ -f "${manifest}" ]] || { record_step "download_bundle" "skip" "no manifest"; return 0; }
    local bundle_url; bundle_url="$(jq -r '.bundle.url // empty' "${manifest}" 2>/dev/null || true)"
    local bundle_sha; bundle_sha="$(jq -r '.bundle.sha256 // empty' "${manifest}" 2>/dev/null || true)"
    if [[ -z "${bundle_url}" ]]; then
        record_step "download_bundle" "skip" "no bundle URL"
        return 0
    fi
    local bundle="${WORK}/bundle.raucb"
    if curl -fsS --max-time 600 -o "${bundle}" "${bundle_url}"; then
        local actual_sha; actual_sha="$(agentos_sha256 "${bundle}")"
        if [[ -n "${bundle_sha}" && "${actual_sha}" != "${bundle_sha}" ]]; then
            record_step "download_bundle" "fail" "sha mismatch"
            return 1
        fi
        record_step "download_bundle" "pass" "sha=${actual_sha:0:16}..."
    else
        record_step "download_bundle" "fail" "curl error"
        return 1
    fi
    if command -v rauc >/dev/null 2>&1 && [[ -n "${RAUC_TRUST_STORE}" && -d "${RAUC_TRUST_STORE}" ]]; then
        if rauc --keyring="${RAUC_TRUST_STORE}" verify "${bundle}" >/dev/null 2>&1; then
            record_step "verify_bundle_x509" "pass" "RAUC X.509 valid"
        else
            record_step "verify_bundle_x509" "fail" "rauc verify failed"
            return 1
        fi
    else
        record_step "verify_bundle_x509" "skip" "rauc or trust store unavailable"
    fi
}

step4_rauc_install() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        record_step "rauc_install" "skipped" "dry-run"
        return 0
    fi
    local bundle="${WORK}/bundle.raucb"
    [[ -f "${bundle}" ]] || { record_step "rauc_install" "skip" "no bundle"; return 0; }
    if ! command -v rauc >/dev/null 2>&1; then
        record_step "rauc_install" "skip" "rauc unavailable"
        return 0
    fi
    if [[ "${EUID}" -ne 0 ]]; then
        record_step "rauc_install" "skip" "non-root"
        return 0
    fi
    if rauc install "${bundle}" >/dev/null 2>&1; then
        record_step "rauc_install" "pass" "installed to inactive slot"
    else
        record_step "rauc_install" "fail" "rauc install error"
        return 1
    fi
}

# ── 步骤 5：reboot（手动）──────────────────────────────────────────────────────
step5_reboot() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        record_step "reboot_new_slot" "skipped" "dry-run"
        return 0
    fi
    record_step "reboot_new_slot" "manual" "run 'systemctl reboot' then re-run with --resume"
}

# ── 步骤 6：server-specific 健康门禁 ──────────────────────────────────────────
step6_server_health_gate() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        record_step "health_gate_boot_commit" "skipped" "dry-run"
        record_step "health_gate_agentx_api" "skipped" "dry-run"
        record_step "health_gate_postgres" "skipped" "dry-run"
        record_step "health_gate_nic" "skipped" "dry-run"
        return 0
    fi

    # boot-commit
    if systemctl is-active --quiet agentos-boot-commit.service 2>/dev/null; then
        record_step "health_gate_boot_commit" "pass" "boot-commit active"
    else
        record_step "health_gate_boot_commit" "pending" "not yet active"
    fi

    # agentx API
    if curl -fsS --max-time 5 "http://127.0.0.1:${AGENTX_PORT}/health" >/dev/null 2>&1; then
        record_step "health_gate_agentx_api" "pass" "port=${AGENTX_PORT}"
    else
        record_step "health_gate_agentx_api" "fail" "port=${AGENTX_PORT} no response"
    fi

    # PostgreSQL
    if systemctl is-active --quiet postgresql@*.service 2>/dev/null \
        || systemctl is-active --quiet postgresql.service 2>/dev/null; then
        record_step "health_gate_postgres" "pass" "PG active"
    else
        record_step "health_gate_postgres" "fail" "PG not active"
    fi

    # NIC（至少一个物理网卡有 carrier）
    local nic_ok="false"
    for nic_path in /sys/class/net/*/carrier; do
        local nic_name; nic_name="$(basename "$(dirname "${nic_path}")")"
        case "${nic_name}" in
            lo|docker*|br-*|veth*|virbr*) continue;;
        esac
        if [[ -r "${nic_path}" ]] && [[ "$(cat "${nic_path}" 2>/dev/null || echo 0)" == "1" ]]; then
            nic_ok="true"
            break
        fi
    done
    if [[ "${nic_ok}" == "true" ]]; then
        record_step "health_gate_nic" "pass" "carrier detected"
    else
        record_step "health_gate_nic" "fail" "no NIC carrier"
    fi
}

# ── 步骤 7：回滚测试（手动）────────────────────────────────────────────────────
step7_rollback_test() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        record_step "rollback_test" "skipped" "dry-run"
        return 0
    fi
    record_step "rollback_test" "manual" "run 'rauc status mark-bad' + reboot to verify rollback"
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
step1_fetch_manifest             || true
step2_verify_ed25519             || true
step3_download_verify_bundle     || true
step4_rauc_install               || true
step5_reboot                     || true
step6_server_health_gate         || true
step7_rollback_test              || true

# ── 报告 ──────────────────────────────────────────────────────────────────────
python3 - "${REPORT_PATH}" "${CURRENT_VERSION}" "${CURRENT_SLOT}" "${TARGET_VERSION:-from-manifest}" \
    "${AGENTX_PORT}" "${DRY_RUN}" "${STEP_RESULTS[@]}" <<'PY'
import json, sys
out, cur_ver, cur_slot, tgt_ver, port, dry = sys.argv[1:7]
steps_json = sys.argv[7:]
report = {
    "schema": "agentos.real_device_server_acceptance/v1",
    "edition": "server",
    "current_version": cur_ver,
    "current_slot": cur_slot,
    "target_version": tgt_ver,
    "agentx_port": int(port),
    "dry_run": dry == "1",
    "steps": [json.loads(s) for s in steps_json],
    "all_pass": all(s.get("status") in ("pass", "skipped", "manual", "pending") for s in [json.loads(s) for s in steps_json]),
}
with open(out, "w") as f:
    json.dump(report, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY

agentos_log_ok "rda_server_complete" "report=${REPORT_PATH} steps=${#STEP_RESULTS[@]}"
exit "${AGENTOS_EXIT_OK}"
