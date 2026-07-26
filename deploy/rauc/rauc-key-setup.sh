#!/usr/bin/env bash
# ═════════════════════════════════════════════════════════════════════════
# DEPRECATED (v2.2 · 2026-07-26)
# RAUC 槽位管理方案已废弃，改单槽位 + btrfs 快照 + recovery 分区。
# 本文件保留仅为考古/回滚参考，新发版/MR 不得在新代码路径中引用。
# 详见 docs/DESIGN-reinstall-upgrade-v2-single-slot-snapshot.md
# ═════════════════════════════════════════════════════════════════════════
# AgentOS X — RAUC X.509 签名 key 生成与设置（shell 池脚本）
#
# 生成 RAUC 内层签名用的 X.509 证书 + 私钥（CMS 签名链）。
# 两层签名信任链（health-contract.json::signing_trust）：
#   外层 Ed25519（channel manifest）与内层 X.509 CMS（RAUC bundle）相互独立。
#
# 模式：
#   --offline-root=false（默认）：单层自签 CA + 签名 leaf
#       rauc-ca.pem   (自签 CA，→ 设备 trust store)
#       rauc-cert.pem (签名 leaf，由 CA 签发)
#       rauc-key.pem  (签名私钥)
#   --offline-root=true：分层签名（对齐 signing-config.json::key_layers）
#       rauc-root-ca.pem  + rauc-root-key.pem (离线 root CA，air-gapped)
#       rauc-ca.pem   (在线 intermediate CA，由 root 签发，→ 设备 trust store)
#       rauc-cert.pem (签名 leaf，由 intermediate 签发)
#       rauc-key.pem  (签名私钥，在线 signing server 保管)
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/有效期，均通过参数注入
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#
# 用法：
#   rauc-key-setup.sh \
#     --key-dir <output dir> \
#     --common-name <CN> \
#     --validity-days <N> \
#     --offline-root <true|false>
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

# ── 参数解析 ─────────────────────────────────────────────────────────────────
KEY_DIR=""
COMMON_NAME=""
VALIDITY_DAYS=""
OFFLINE_ROOT="false"

usage() {
    cat >&2 <<USAGE
Usage: rauc-key-setup.sh --key-dir <output dir> \\
  --common-name <CN> --validity-days <N> [--offline-root <true|false>]

Required:
  --key-dir         output directory for key/cert material
  --common-name     X.509 CN for the signing cert (e.g. agentos-x-desktop-prod)
  --validity-days   cert validity in days (e.g. 365)

Optional:
  --offline-root    true: layered offline root CA + online intermediate CA
                    false (default): single self-signed CA + signing leaf
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --key-dir)       KEY_DIR="$2"; shift 2;;
        --common-name)   COMMON_NAME="$2"; shift 2;;
        --validity-days) VALIDITY_DAYS="$2"; shift 2;;
        --offline-root)  OFFLINE_ROOT="$2"; shift 2;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "rauc_key_setup_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

require_arg() {
    local name="$1" val="$2"
    if [[ -z "${val}" ]]; then
        agentos_log_error "rauc_key_setup_arg" "missing required argument: --${name}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi
}
require_arg "key-dir"       "${KEY_DIR}"
require_arg "common-name"   "${COMMON_NAME}"
require_arg "validity-days" "${VALIDITY_DAYS}"

case "${OFFLINE_ROOT}" in
    true|false) ;;
    *)
        agentos_log_error "rauc_key_setup_arg" \
            "--offline-root must be true|false, got: ${OFFLINE_ROOT}"
        exit "${AGENTOS_EXIT_UNKNOWN}"
        ;;
esac

if ! [[ "${VALIDITY_DAYS}" =~ ^[0-9]+$ && "${VALIDITY_DAYS}" -gt 0 ]]; then
    agentos_log_error "rauc_key_setup_arg" \
        "--validity-days must be a positive integer, got: ${VALIDITY_DAYS}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

if ! command -v openssl >/dev/null 2>&1; then
    agentos_log_error "rauc_key_setup" "openssl not found; required for X.509 generation"
    exit "${AGENTOS_EXIT_BUNDLE_SIG}"
fi

mkdir -p "${KEY_DIR}"

GENERATED_TS="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

agentos_log_info "rauc_key_setup_start" \
    "key_dir=${KEY_DIR} cn=${COMMON_NAME} validity=${VALIDITY_DAYS} offline_root=${OFFLINE_ROOT}"

# ── 辅助：写 openssl ext 文件 ─────────────────────────────────────────────────
EXT_DIR="$(mktemp -d -t agentos-rauc-key.XXXXXX)"
cleanup() { rm -rf "${EXT_DIR}"; }
trap cleanup EXIT

cat > "${EXT_DIR}/ca.ext" <<'EOF'
basicConstraints = critical, CA:TRUE
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid:always, issuer
EOF

cat > "${EXT_DIR}/leaf.ext" <<'EOF'
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature
extendedKeyUsage = codeSigning
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid:always, issuer
EOF

# ── key id 提取（SHA256 fingerprint）──────────────────────────────────────────
fingerprint_of() {
    local cert="$1"
    openssl x509 -in "${cert}" -noout -fingerprint -sha256 2>/dev/null \
        | sed -E 's/^sha256 Fingerprint=//; s/://g'
}

# ── 模式 A：单层自签 CA + 签名 leaf ───────────────────────────────────────────
generate_single_layer() {
    local ca_key="${KEY_DIR}/rauc-ca.key"
    local ca_cert="${KEY_DIR}/rauc-ca.pem"
    local leaf_key="${KEY_DIR}/rauc-key.pem"
    local leaf_cert="${KEY_DIR}/rauc-cert.pem"

    # 自签 CA
    openssl req -x509 -newkey rsa:4096 -sha256 -days "${VALIDITY_DAYS}" \
        -nodes -keyout "${ca_key}" -out "${ca_cert}" \
        -subj "/CN=${COMMON_NAME} CA/O=AgentOS X" \
        -extensions v3_ca -config <(cat <<EOF
[req]
distinguished_name = dn
[dn]
[v3_ca]
basicConstraints = critical, CA:TRUE
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
EOF
) 2>/dev/null

    # 签名 leaf CSR
    local leaf_csr="${EXT_DIR}/leaf.csr"
    openssl req -newkey rsa:4096 -sha256 -nodes \
        -keyout "${leaf_key}" -out "${leaf_csr}" \
        -subj "/CN=${COMMON_NAME}/O=AgentOS X" 2>/dev/null

    # CA 签 leaf
    openssl x509 -req -sha256 -days "${VALIDITY_DAYS}" \
        -in "${leaf_csr}" -CA "${ca_cert}" -CAkey "${ca_key}" \
        -CAcreateserial -out "${leaf_cert}" \
        -extfile "${EXT_DIR}/leaf.ext" 2>/dev/null

    rm -f "${leaf_csr}"
    # 移除 CA 私钥（CA 证书 rauc-ca.pem 保留入 trust store；CA 私钥单独留 .key）
    chmod 600 "${ca_key}" "${leaf_key}"
}

# ── 模式 B：离线 root CA + 在线 intermediate CA + 签名 leaf ─────────────────────
generate_offline_root() {
    local root_key="${KEY_DIR}/rauc-root-key.pem"
    local root_cert="${KEY_DIR}/rauc-root-ca.pem"
    local int_key="${KEY_DIR}/rauc-int.key"
    local int_cert="${KEY_DIR}/rauc-ca.pem"
    local leaf_key="${KEY_DIR}/rauc-key.pem"
    local leaf_cert="${KEY_DIR}/rauc-cert.pem"

    # 1. 离线 root CA（自签）
    openssl req -x509 -newkey rsa:4096 -sha256 -days "${VALIDITY_DAYS}" \
        -nodes -keyout "${root_key}" -out "${root_cert}" \
        -subj "/CN=${COMMON_NAME} Root CA/O=AgentOS X" \
        -extensions v3_ca -config <(cat <<EOF
[req]
distinguished_name = dn
[dn]
[v3_ca]
basicConstraints = critical, CA:TRUE
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
EOF
) 2>/dev/null

    # 2. intermediate CA CSR（在线 signing server 持有）
    local int_csr="${EXT_DIR}/int.csr"
    openssl req -newkey rsa:4096 -sha256 -nodes \
        -keyout "${int_key}" -out "${int_csr}" \
        -subj "/CN=${COMMON_NAME} Intermediate CA/O=AgentOS X" 2>/dev/null

    # 3. root 签 intermediate（离线操作；此处同机模拟，生产应 air-gapped）
    openssl x509 -req -sha256 -days "${VALIDITY_DAYS}" \
        -in "${int_csr}" -CA "${root_cert}" -CAkey "${root_key}" \
        -CAcreateserial -out "${int_cert}" \
        -extfile "${EXT_DIR}/ca.ext" 2>/dev/null
    rm -f "${int_csr}"

    # 4. 签名 leaf CSR
    local leaf_csr="${EXT_DIR}/leaf.csr"
    openssl req -newkey rsa:4096 -sha256 -nodes \
        -keyout "${leaf_key}" -out "${leaf_csr}" \
        -subj "/CN=${COMMON_NAME}/O=AgentOS X" 2>/dev/null

    # 5. intermediate 签 leaf
    openssl x509 -req -sha256 -days "${VALIDITY_DAYS}" \
        -in "${leaf_csr}" -CA "${int_cert}" -CAkey "${int_key}" \
        -CAcreateserial -out "${leaf_cert}" \
        -extfile "${EXT_DIR}/leaf.ext" 2>/dev/null
    rm -f "${leaf_csr}"

    chmod 600 "${root_key}" "${int_key}" "${leaf_key}"
}

# ── 执行生成 ─────────────────────────────────────────────────────────────────
ROOT_FP=""
INT_FP=""
LEAF_FP=""
IS_OFFLINE="false"

if [[ "${OFFLINE_ROOT}" == "true" ]]; then
    IS_OFFLINE="true"
    generate_offline_root
    ROOT_FP="$(fingerprint_of "${KEY_DIR}/rauc-root-ca.pem")"
    INT_FP="$(fingerprint_of "${KEY_DIR}/rauc-ca.pem")"
    LEAF_FP="$(fingerprint_of "${KEY_DIR}/rauc-cert.pem")"
else
    generate_single_layer
    INT_FP="$(fingerprint_of "${KEY_DIR}/rauc-ca.pem")"
    LEAF_FP="$(fingerprint_of "${KEY_DIR}/rauc-cert.pem")"
fi

# ── 初始化 revoked-keys.json（key-rotation.sh 维护）────────────────────────────
REVOKED_FILE="${KEY_DIR}/revoked-keys.json"
if [[ ! -f "${REVOKED_FILE}" ]]; then
    printf '%s\n' '{"schema":"agentos.rauc.revoked_keys/v1","revoked":[]}' > "${REVOKED_FILE}"
fi

# ── 输出 key manifest（JSON）───────────────────────────────────────────────────
MANIFEST_PATH="${KEY_DIR}/key-manifest.json"
python3 - "${MANIFEST_PATH}" \
    "${COMMON_NAME}" "${VALIDITY_DAYS}" "${GENERATED_TS}" \
    "${IS_OFFLINE}" "${ROOT_FP}" "${INT_FP}" "${LEAF_FP}" <<'PY'
import json, sys

(out_path, cn, validity, ts, is_offline, root_fp, int_fp, leaf_fp) = sys.argv[1:]

manifest = {
    "schema": "agentos.rauc.key_manifest/v1",
    "common_name": cn,
    "validity_days": int(validity),
    "generated_timestamp": ts,
    "offline_root": is_offline == "true",
    "trust_store_anchor": {
        "file": "rauc-ca.pem",
        "sha256_fingerprint": int_fp,
        "role": "device trust store (RAUC keyring)",
    },
    "signing_cert": {
        "file": "rauc-cert.pem",
        "sha256_fingerprint": leaf_fp,
        "role": "bundle CMS signing",
    },
    "signing_key": {
        "file": "rauc-key.pem",
        "role": "bundle CMS signing private key (offline safekeeping)",
    },
    "key_id": leaf_fp,
}
if is_offline == "true":
    manifest["offline_root_ca"] = {
        "cert_file": "rauc-root-ca.pem",
        "key_file": "rauc-root-key.pem",
        "sha256_fingerprint": root_fp,
        "role": "signs intermediate CA; air-gapped storage",
    }
    manifest["intermediate_ca"] = {
        "cert_file": "rauc-ca.pem",
        "key_file": "rauc-int.key",
        "sha256_fingerprint": int_fp,
        "role": "online signing server; signs bundle leaf",
    }

with open(out_path, "w") as f:
    json.dump(manifest, f, indent=2, sort_keys=True)
print(f"OK: wrote {out_path}")
PY

if [[ ! -f "${MANIFEST_PATH}" ]]; then
    agentos_log_error "rauc_key_setup" "failed to write key-manifest.json"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "rauc_key_setup_complete" \
    "key_dir=${KEY_DIR} cn=${COMMON_NAME} offline_root=${IS_OFFLINE} key_id=${LEAF_FP} trust_anchor=${INT_FP} manifest=${MANIFEST_PATH}"

exit "${AGENTOS_EXIT_OK}"
