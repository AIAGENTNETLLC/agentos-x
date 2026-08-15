#!/usr/bin/env bash
# ═════════════════════════════════════════════════════════════════════════
# DEPRECATED (v2.2 · 2026-07-26)
# RAUC 槽位管理方案已废弃，改单槽位 + btrfs 快照 + recovery 分区。
# 本文件保留仅为考古/回滚参考，新发版/MR 不得在新代码路径中引用。
# Legacy RAUC helper. Current path is single-slot + recovery.
# ═════════════════════════════════════════════════════════════════════════
# AgentOS X — RAUC 签名 key 轮换 / 吊销 / 校验（shell 池脚本）
#
# 维护 RAUC X.509 内层签名 key 的生命周期，对齐 signing-config.json::rotation：
#   - rotate：生成新 key pair（调用 rauc-key-setup.sh 逻辑），把旧 key_id 写入
#             revoked-keys.json，输出新 trust store + key rotation receipt
#   - revoke：把指定 key_id 加入 revoked-keys.json（CRL 投影）
#   - verify ：检查当前签名 cert 是否过期 / 是否在 revoked-keys.json 中
#
# 设备侧 RAUC 在 verify bundle 时：
#   1. CMS 验签（rauc-cert.pem 签 bundle）
#   2. cert chain 验证（rauc-cert.pem 由 rauc-ca.pem 签发）
#   3. CRL 检查（本脚本产出的 revoked-keys.json 是 CRL 的源，分发到设备后
#      agentos-updated 在外层 Ed25519 验签后做二次吊销校验）
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本，均通过参数注入
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#
# 用法：
#   key-rotation.sh --action rotate|revoke|verify \
#     --key-dir <dir> \
#     [--common-name <CN>] [--validity-days <N>] [--offline-root <bool>] \
#     [--old-key-id <id>] [--new-key-id <id>] [--reason <text>]
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

SELF_DIR="$(cd "$(dirname "$0")" && pwd)"

# ── 参数解析 ─────────────────────────────────────────────────────────────────
ACTION=""
KEY_DIR=""
COMMON_NAME=""
VALIDITY_DAYS="365"
OFFLINE_ROOT="false"
OLD_KEY_ID=""
NEW_KEY_ID=""
REASON="rotation"

usage() {
    cat >&2 <<USAGE
Usage: key-rotation.sh --action rotate|revoke|verify --key-dir <dir> \\
  [--common-name <CN>] [--validity-days <N>] [--offline-root <bool>] \\
  [--old-key-id <id>] [--new-key-id <id>] [--reason <text>]

Required:
  --action        rotate | revoke | verify
  --key-dir       key/cert directory (must contain key-manifest.json for verify)

Action-specific:
  rotate:  --common-name (req) --validity-days (default 365) --offline-root
           --old-key-id (default: current key_id from key-manifest.json)
  revoke:  --old-key-id (req, the key to revoke) --reason
  verify:  (checks rauc-cert.pem expiry + revoked-keys.json membership)
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --action)        ACTION="$2"; shift 2;;
        --key-dir)       KEY_DIR="$2"; shift 2;;
        --common-name)   COMMON_NAME="$2"; shift 2;;
        --validity-days) VALIDITY_DAYS="$2"; shift 2;;
        --offline-root)  OFFLINE_ROOT="$2"; shift 2;;
        --old-key-id)    OLD_KEY_ID="$2"; shift 2;;
        --new-key-id)    NEW_KEY_ID="$2"; shift 2;;
        --reason)        REASON="$2"; shift 2;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "key_rotation_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

require_arg() {
    local name="$1" val="$2"
    if [[ -z "${val}" ]]; then
        agentos_log_error "key_rotation_arg" "missing required argument: --${name}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi
}
require_arg "action"  "${ACTION}"
require_arg "key-dir" "${KEY_DIR}"

case "${ACTION}" in
    rotate|revoke|verify) ;;
    *)
        agentos_log_error "key_rotation_action" "invalid action: ${ACTION} (rotate|revoke|verify)"
        exit "${AGENTOS_EXIT_UNKNOWN}"
        ;;
esac

if [[ ! -d "${KEY_DIR}" ]]; then
    agentos_log_error "key_rotation" "key-dir not found: ${KEY_DIR}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

REVOKED_FILE="${KEY_DIR}/revoked-keys.json"
MANIFEST_FILE="${KEY_DIR}/key-manifest.json"

# 确保 revoked-keys.json 存在
ensure_revoked_file() {
    if [[ ! -f "${REVOKED_FILE}" ]]; then
        printf '%s\n' '{"schema":"agentos.rauc.revoked_keys/v1","revoked":[]}' > "${REVOKED_FILE}"
    fi
}

# 读取当前 key_id（从 key-manifest.json）
current_key_id() {
    if [[ ! -f "${MANIFEST_FILE}" ]]; then
        echo ""
        return
    fi
    python3 -c "import json,sys; print(json.load(open(sys.argv[1])).get('key_id',''))" "${MANIFEST_FILE}" 2>/dev/null || echo ""
}

ROTATION_TS="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
RECEIPT_PATH="${KEY_DIR}/key-rotation-receipt.json"

agentos_log_info "key_rotation_start" "action=${ACTION} key_dir=${KEY_DIR}"

# ── action: rotate ───────────────────────────────────────────────────────────
do_rotate() {
    require_arg "common-name" "${COMMON_NAME}"
    if ! [[ "${VALIDITY_DAYS}" =~ ^[0-9]+$ && "${VALIDITY_DAYS}" -gt 0 ]]; then
        agentos_log_error "key_rotation" "validity-days must be positive integer"
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi

    # 旧 key_id：CLI > 当前 manifest
    if [[ -z "${OLD_KEY_ID}" ]]; then
        OLD_KEY_ID="$(current_key_id)"
    fi
    if [[ -z "${OLD_KEY_ID}" ]]; then
        agentos_log_warn "key_rotation" "no old-key-id and no current key-manifest.json; rotate as initial"
    fi

    # 备份旧 key material
    BACKUP_DIR="${KEY_DIR}/backup-${ROTATION_TS//[:]/-}"
    if [[ -f "${MANIFEST_FILE}" ]]; then
        mkdir -p "${BACKUP_DIR}"
        cp -a "${KEY_DIR}"/rauc-*.pem "${BACKUP_DIR}/" 2>/dev/null || true
        cp -a "${KEY_DIR}"/rauc-*.key "${BACKUP_DIR}/" 2>/dev/null || true
        cp -a "${MANIFEST_FILE}" "${BACKUP_DIR}/" 2>/dev/null || true
        cp -a "${REVOKED_FILE}" "${BACKUP_DIR}/" 2>/dev/null || true
        agentos_log_ok "key_rotation" "backed up old key material to ${BACKUP_DIR}"
    fi

    # 生成新 key pair（委托 rauc-key-setup.sh，复用同一 X.509 生成逻辑）
    "${SELF_DIR}/rauc-key-setup.sh" \
        --key-dir "${KEY_DIR}" \
        --common-name "${COMMON_NAME}" \
        --validity-days "${VALIDITY_DAYS}" \
        --offline-root "${OFFLINE_ROOT}"

    NEW_KEY_ID="$(current_key_id)"
    if [[ -z "${NEW_KEY_ID}" ]]; then
        agentos_log_error "key_rotation" "new key-manifest.json missing key_id after rotate"
        exit "${AGENTOS_EXIT_BUNDLE_SIG}"
    fi

    # 把旧 key_id 写入 revoked-keys.json
    ensure_revoked_file
    if [[ -n "${OLD_KEY_ID}" ]]; then
        python3 - "${REVOKED_FILE}" "${OLD_KEY_ID}" "${ROTATION_TS}" "${REASON}" <<'PY'
import json, sys
(path, key_id, ts, reason) = sys.argv[1:]
with open(path) as f:
    doc = json.load(f)
revoked = doc.setdefault("revoked", [])
if not any(e.get("key_id") == key_id for e in revoked):
    revoked.append({"key_id": key_id, "revoked_at": ts, "reason": reason})
with open(path, "w") as f:
    json.dump(doc, f, indent=2, sort_keys=True)
print(f"OK: revoked {key_id}")
PY
    fi

    # 输出 receipt
    python3 - "${RECEIPT_PATH}" "rotate" "${ROTATION_TS}" \
        "${OLD_KEY_ID}" "${NEW_KEY_ID}" "${BACKUP_DIR:-}" "${REASON}" <<'PY'
import json, sys
(out, action, ts, old_id, new_id, backup, reason) = sys.argv[1:]
receipt = {
    "schema": "agentos.rauc.key_rotation_receipt/v1",
    "action": action,
    "timestamp": ts,
    "old_key_id": old_id,
    "new_key_id": new_id,
    "backup_dir": backup,
    "reason": reason,
    "trust_store_updated": True,
}
with open(out, "w") as f:
    json.dump(receipt, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY

    agentos_log_ok "key_rotation_complete" \
        "action=rotate old=${OLD_KEY_ID:-none} new=${NEW_KEY_ID} backup=${BACKUP_DIR:-none} receipt=${RECEIPT_PATH}"
}

# ── action: revoke ───────────────────────────────────────────────────────────
do_revoke() {
    require_arg "old-key-id" "${OLD_KEY_ID}"
    ensure_revoked_file

    # 检查是否已吊销
    already="$(python3 -c "
import json,sys
doc=json.load(open(sys.argv[1]))
print('yes' if any(e.get('key_id')==sys.argv[2] for e in doc.get('revoked',[])) else 'no')
" "${REVOKED_FILE}" "${OLD_KEY_ID}" 2>/dev/null || echo "no")"
    if [[ "${already}" == "yes" ]]; then
        agentos_log_warn "key_rotation" "key ${OLD_KEY_ID} already revoked; no-op"
    fi

    python3 - "${REVOKED_FILE}" "${OLD_KEY_ID}" "${ROTATION_TS}" "${REASON}" <<'PY'
import json, sys
(path, key_id, ts, reason) = sys.argv[1:]
with open(path) as f:
    doc = json.load(f)
revoked = doc.setdefault("revoked", [])
if not any(e.get("key_id") == key_id for e in revoked):
    revoked.append({"key_id": key_id, "revoked_at": ts, "reason": reason})
with open(path, "w") as f:
    json.dump(doc, f, indent=2, sort_keys=True)
print("OK")
PY

    python3 - "${RECEIPT_PATH}" "revoke" "${ROTATION_TS}" "${OLD_KEY_ID}" "${REASON}" <<'PY'
import json, sys
(out, action, ts, key_id, reason) = sys.argv[1:]
receipt = {
    "schema": "agentos.rauc.key_rotation_receipt/v1",
    "action": action,
    "timestamp": ts,
    "revoked_key_id": key_id,
    "reason": reason,
    "crl_updated": True,
}
with open(out, "w") as f:
    json.dump(receipt, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY

    agentos_log_ok "key_rotation_complete" \
        "action=revoke key_id=${OLD_KEY_ID} reason=${REASON} receipt=${RECEIPT_PATH}"
}

# ── action: verify ───────────────────────────────────────────────────────────
do_verify() {
    local cert="${KEY_DIR}/rauc-cert.pem"
    if [[ ! -f "${cert}" ]]; then
        agentos_log_error "key_rotation_verify" "rauc-cert.pem not found: ${cert}"
        exit "${AGENTOS_EXIT_BUNDLE_SIG}"
    fi
    if ! command -v openssl >/dev/null 2>&1; then
        agentos_log_error "key_rotation_verify" "openssl not found"
        exit "${AGENTOS_EXIT_BUNDLE_SIG}"
    fi

    # 过期检查（30 天预警窗口）
    local expiry_status="unknown"
    local days_left=""
    if openssl x509 -checkend 2592000 -noout -in "${cert}" >/dev/null 2>&1; then
        expiry_status="valid"
        # 计算剩余天数
        end_date="$(openssl x509 -in "${cert}" -noout -enddate 2>/dev/null | cut -d= -f2)"
        if [[ -n "${end_date}" ]]; then
            days_left="$(python3 -c "
import sys, datetime
try:
    end = datetime.datetime.strptime(sys.argv[1], '%b %d %H:%M:%S %Y %Z')
    delta = end - datetime.datetime.utcnow()
    print(max(int(delta.total_seconds()//86400), 0))
except Exception:
    print('')
" "${end_date}" 2>/dev/null || echo "")"
        fi
    else
        expiry_status="expired_or_expiring"
    fi

    # 吊销检查
    local current_id
    current_id="$(current_key_id)"
    ensure_revoked_file
    local revoked_status="not_revoked"
    if [[ -n "${current_id}" ]]; then
        revoked_status="$(python3 -c "
import json,sys
doc=json.load(open(sys.argv[1]))
print('revoked' if any(e.get('key_id')==sys.argv[2] for e in doc.get('revoked',[])) else 'not_revoked')
" "${REVOKED_FILE}" "${current_id}" 2>/dev/null || echo "unknown")"
    fi

    # 综合判定
    local overall="ok"
    if [[ "${expiry_status}" != "valid" ]]; then
        overall="expired_or_expiring"
    fi
    if [[ "${revoked_status}" == "revoked" ]]; then
        overall="revoked"
    fi

    python3 - "${RECEIPT_PATH}" "verify" "${ROTATION_TS}" \
        "${current_id}" "${expiry_status}" "${days_left:-}" "${revoked_status}" "${overall}" <<'PY'
import json, sys
(out, action, ts, key_id, expiry, days_left, revoked, overall) = sys.argv[1:]
receipt = {
    "schema": "agentos.rauc.key_rotation_receipt/v1",
    "action": action,
    "timestamp": ts,
    "key_id": key_id,
    "expiry_status": expiry,
    "days_until_expiry": int(days_left) if days_left.isdigit() else None,
    "revocation_status": revoked,
    "overall": overall,
}
with open(out, "w") as f:
    json.dump(receipt, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY

    agentos_log_ok "key_rotation_complete" \
        "action=verify key_id=${current_id:-none} expiry=${expiry_status} days_left=${days_left:-?} revoked=${revoked_status} overall=${overall} receipt=${RECEIPT_PATH}"

    # verify 模式：吊销 / 过期返回非零，便于 CI gate
    if [[ "${overall}" != "ok" ]]; then
        exit "${AGENTOS_EXIT_BUNDLE_SIG}"
    fi
}

# ── 派发 ─────────────────────────────────────────────────────────────────────
case "${ACTION}" in
    rotate) do_rotate ;;
    revoke) do_revoke ;;
    verify) do_verify  ;;
esac

exit "${AGENTOS_EXIT_OK}"
