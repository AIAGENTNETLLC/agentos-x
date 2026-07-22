#!/usr/bin/env bash
# AgentOS X — 真机验收 Preflight 检查（shell 池脚本）
#
# Task 22: 真机公开 OTA 验收前的设备就绪检查。验证设备型号/edition/磁盘/网络/
# 证书/密钥/PG 数据/AGPK 列表满足验收前置条件。
#
# 输出：<work-dir>/preflight-report.json
# 退出码：0 通过 / 非 0 失败（AGENTOS_EXIT_*）
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
#   - 不硬编码路径/版本，均通过参数注入
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
EDITION=""
DEVICE_MODEL=""
REPORT_PATH=""

usage() {
    cat >&2 <<USAGE
Usage: preflight-real-device.sh --edition desktop|server \\
  [--device-model <model>] [--work-dir <dir>] [--report <path>] [--dry-run]

Required:
  --edition         target edition (desktop|server) for acceptance test

Optional:
  --device-model    device model string (default: auto-detect via DMI)
  --work-dir        work directory (default: \${TMPDIR}/agentos-rda-$$)
  --report          preflight report JSON output path
  --dry-run         print checks without touching hardware
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --edition)       EDITION="$2"; shift 2;;
        --device-model)  DEVICE_MODEL="$2"; shift 2;;
        --work-dir)      WORK="$2"; shift 2;;
        --report)        REPORT_PATH="$2"; shift 2;;
        --dry-run)       DRY_RUN=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "rda_preflight_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

[[ -n "${EDITION}" ]] || { agentos_log_error "rda_preflight_arg" "--edition required"; usage; exit "${AGENTOS_EXIT_UNKNOWN}"; }
case "${EDITION}" in
    desktop|server) ;;
    *) agentos_log_error "rda_preflight_arg" "edition must be desktop|server, got: ${EDITION}"; exit "${AGENTOS_EXIT_UNKNOWN}";;
esac

WORK="${WORK:-${TMPDIR:-/tmp}/agentos-rda-$$}"
mkdir -p "${WORK}"
REPORT_PATH="${REPORT_PATH:-${WORK}/preflight-report.json}"

agentos_log_info "rda_preflight_start" \
    "edition=${EDITION} model=${DEVICE_MODEL:-auto} dry_run=${DRY_RUN}"

# ── 检查项 ────────────────────────────────────────────────────────────────────
check_item() {
    local name="$1" status="$2" detail="${3:-}"
    local ts; ts="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    python3 -c "
import json, sys
name, status, detail, ts = sys.argv[1:5]
print(json.dumps({'name': name, 'status': status, 'detail': detail, 'timestamp': ts}))
" "${name}" "${status}" "${detail}" "${ts}"
}

# 1. 设备型号探测
if [[ -z "${DEVICE_MODEL}" ]]; then
    if [[ -f /sys/class/dmi/id/product_name ]]; then
        DEVICE_MODEL="$(tr -d '\n' < /sys/class/dmi/id/product_name 2>/dev/null || echo unknown)"
    else
        DEVICE_MODEL="unknown"
    fi
fi

# 2. 当前 edition（/etc/os-release AGENTOS_EDITION 或 agentos-release）
CURRENT_EDITION="unknown"
if [[ -f /etc/os-release ]]; then
    CURRENT_EDITION="$(. /etc/os-release 2>/dev/null && echo "${AGENTOS_EDITION:-${EDITION_ID:-unknown}}" || echo unknown)"
fi

# 3. 磁盘布局（A/B/Data/Recovery/ESP）
LAYOUT_OK="false"
if [[ "${DRY_RUN}" -eq 1 ]]; then
    LAYOUT_OK="skipped"
elif command -v lsblk >/dev/null 2>&1; then
    if lsblk -o PARTLABEL -n 2>/dev/null | grep -qi "agentos-root-a" \
        && lsblk -o PARTLABEL -n 2>/dev/null | grep -qi "agentos-root-b" \
        && lsblk -o PARTLABEL -n 2>/dev/null | grep -qi "agentos-data"; then
        LAYOUT_OK="true"
    fi
fi

# 4. 网络连通性（agentnet.ink 后端）
NET_OK="false"
if [[ "${DRY_RUN}" -eq 1 ]]; then
    NET_OK="skipped"
elif command -v curl >/dev/null 2>&1; then
    if curl -fsS --max-time 10 "https://agentnet.ink/health" >/dev/null 2>&1; then
        NET_OK="true"
    fi
fi

# 5. 设备证书/密钥
IDENTITY_OK="false"
if [[ "${DRY_RUN}" -eq 1 ]]; then
    IDENTITY_OK="skipped"
else
    if [[ -f /etc/agentos/identity.json && -d /etc/agentos/certs ]]; then
        IDENTITY_OK="true"
    fi
fi

# 6. PG 数据
PG_OK="false"
if [[ "${DRY_RUN}" -eq 1 ]]; then
    PG_OK="skipped"
elif [[ -d /data/@postgres ]]; then
    PG_OK="true"
fi

# 7. AGPK 列表
AGPK_COUNT=0
AGPK_OK="false"
if [[ "${DRY_RUN}" -eq 1 ]]; then
    AGPK_OK="skipped"
elif [[ -d /data/@agpk ]]; then
    AGPK_COUNT="$(ls -1 /data/@agpk 2>/dev/null | wc -l || echo 0)"
    if [[ "${AGPK_COUNT}" -gt 0 ]]; then
        AGPK_OK="true"
    fi
fi

# 8. RAUC 可用性
RAUC_OK="false"
if [[ "${DRY_RUN}" -eq 1 ]]; then
    RAUC_OK="skipped"
elif command -v rauc >/dev/null 2>&1; then
    RAUC_OK="true"
fi

# ── 生成报告 ──────────────────────────────────────────────────────────────────
python3 - "${REPORT_PATH}" "${EDITION}" "${DEVICE_MODEL}" "${CURRENT_EDITION}" \
    "${LAYOUT_OK}" "${NET_OK}" "${IDENTITY_OK}" "${PG_OK}" "${AGPK_OK}" "${AGPK_COUNT}" \
    "${RAUC_OK}" "${DRY_RUN}" <<'PY'
import json, sys
(out, edition, model, cur_edition, layout, net, ident, pg, agpk, agpk_count, rauc, dry) = sys.argv[1:]
report = {
    "schema": "agentos.real_device_preflight/v1",
    "edition": edition,
    "device_model": model,
    "current_edition": cur_edition,
    "dry_run": dry == "1",
    "checks": [
        {"name": "disk_layout_ab_data",     "status": layout},
        {"name": "network_agentnet_ink",     "status": net},
        {"name": "device_identity_certs",    "status": ident},
        {"name": "pg_data_present",          "status": pg},
        {"name": "agpk_list_nonempty",       "status": agpk, "count": int(agpk_count)},
        {"name": "rauc_available",           "status": rauc},
    ],
    "all_passed": all(c["status"] == "true" or c["status"] == "skipped" for c in [
        {"status": layout}, {"status": net}, {"status": ident},
        {"status": pg}, {"status": agpk}, {"status": rauc},
    ]),
}
with open(out, "w") as f:
    json.dump(report, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY

agentos_log_ok "rda_preflight_complete" \
    "edition=${EDITION} model=${DEVICE_MODEL} layout=${LAYOUT_OK} net=${NET_OK} identity=${IDENTITY_OK} pg=${PG_OK} agpk=${AGPK_OK}(${AGPK_COUNT}) rauc=${RAUC_OK}"

if [[ "${DRY_RUN}" -eq 1 ]]; then
    exit "${AGENTOS_EXIT_OK}"
fi

# live 模式：任一关键检查失败则退出非零
if [[ "${LAYOUT_OK}" != "true" || "${NET_OK}" != "true" || "${IDENTITY_OK}" != "true" || "${RAUC_OK}" != "true" ]]; then
    agentos_log_error "rda_preflight" "one or more critical checks failed (see ${REPORT_PATH})"
    exit "${AGENTOS_EXIT_HARDWARE}"
fi

exit "${AGENTOS_EXIT_OK}"
