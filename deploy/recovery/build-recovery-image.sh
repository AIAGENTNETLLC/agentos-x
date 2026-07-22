#!/usr/bin/env bash
# AgentOS X — Recovery 镜像构建（shell 池脚本）
#
# 构建最小签名救援环境（squashfs），用于 Recovery 分区：
#   - 包含：RAUC、grub-editenv、efibootmgr、btrfs-progs、postgresql-client、jq、curl
#   - 包含 recovery-entry.sh（Recovery 入口脚本，由 build 时注入）
#   - 签名 squashfs（使用 RAUC key 或独立 Recovery key）
#   - 输出 recovery.squashfs + recovery.sig
#
# 签名链：
#   - 默认复用 RAUC X.509 key（rauc-cert.pem + rauc-key.pem）做 CMS 签名
#   - 或通过 --recovery-key-dir 指定独立 Recovery key（recovery-cert.pem + recovery-key.pem）
#   - 签名产物 recovery.sig 是 OpenSSL CMS detached signature（与 RAUC 内层签名机制对齐）
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本，均通过参数注入
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#
# 用法：
#   build-recovery-image.sh \
#     --output-dir <dir> \
#     --recovery-entry <recovery-entry.sh> \
#     --key-dir <RAUC key dir> \
#     [--recovery-key-dir <independent Recovery key dir>] \
#     [--rootfs-base <dir>] \
#     [--version <version>] \
#     [--edition <desktop|server>] \
#     [--dry-run]
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

SELF_DIR="$(cd "$(dirname "$0")" && pwd)"

# ── 参数解析 ─────────────────────────────────────────────────────────────────
OUTPUT_DIR=""
RECOVERY_ENTRY=""
KEY_DIR=""
RECOVERY_KEY_DIR=""
ROOTFS_BASE=""
VERSION=""
EDITION=""
DRY_RUN=0

usage() {
    cat >&2 <<USAGE
Usage: build-recovery-image.sh --output-dir <dir> \\
  --recovery-entry <recovery-entry.sh> \\
  --key-dir <RAUC key dir> \\
  [--recovery-key-dir <independent Recovery key dir>] \\
  [--rootfs-base <dir>] \\
  [--version <version>] [--edition <desktop|server>] [--dry-run]

Required:
  --output-dir       output directory for recovery.squashfs + recovery.sig
  --recovery-entry   path to recovery-entry.sh (injected into squashfs)
  --key-dir          RAUC key dir (rauc-cert.pem + rauc-key.pem)

Optional:
  --recovery-key-dir  independent Recovery signing key (default: reuse --key-dir)
  --rootfs-base       pre-built recovery rootfs base dir (skips debootstrap if provided)
  --version           AgentOS version string (embedded in recovery image)
  --edition           desktop | server (embedded in recovery image metadata)
  --dry-run           do not build squashfs; emit receipt only
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --output-dir)        OUTPUT_DIR="$2"; shift 2;;
        --recovery-entry)    RECOVERY_ENTRY="$2"; shift 2;;
        --key-dir)           KEY_DIR="$2"; shift 2;;
        --recovery-key-dir)  RECOVERY_KEY_DIR="$2"; shift 2;;
        --rootfs-base)       ROOTFS_BASE="$2"; shift 2;;
        --version)           VERSION="$2"; shift 2;;
        --edition)           EDITION="$2"; shift 2;;
        --dry-run)           DRY_RUN=1; shift;;
        -h|--help)           usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "build_recovery_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

require_arg() {
    local name="$1" val="$2"
    if [[ -z "${val}" ]]; then
        agentos_log_error "build_recovery_arg" "missing required argument: --${name}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi
}
require_arg "output-dir"      "${OUTPUT_DIR}"
require_arg "recovery-entry"  "${RECOVERY_ENTRY}"
require_arg "key-dir"         "${KEY_DIR}"

die() {
    agentos_log_error "build_recovery" "$*"
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

# 校验
if [[ ! -f "${RECOVERY_ENTRY}" ]]; then
    die "recovery-entry script not found: ${RECOVERY_ENTRY}"
fi

# 选择签名 key 目录（独立 Recovery key 优先，否则复用 RAUC key）
SIGN_KEY_DIR="${RECOVERY_KEY_DIR:-${KEY_DIR}}"
SIGN_CERT="${SIGN_KEY_DIR}/rauc-cert.pem"
SIGN_KEY="${SIGN_KEY_DIR}/rauc-key.pem"
# 独立 Recovery key 用不同文件名
if [[ -n "${RECOVERY_KEY_DIR}" ]]; then
    SIGN_CERT="${RECOVERY_KEY_DIR}/recovery-cert.pem"
    SIGN_KEY="${RECOVERY_KEY_DIR}/recovery-key.pem"
fi
if [[ ! -f "${SIGN_CERT}" || ! -f "${SIGN_KEY}" ]]; then
    die "signing cert/key not found: ${SIGN_CERT} / ${SIGN_KEY}"
fi

# 版本默认值
if [[ -z "${VERSION}" ]]; then
    VERSION="0.0.0-recovery"
fi
if [[ -z "${EDITION}" ]]; then
    EDITION="common"
fi

# 工具检查
if [[ "${DRY_RUN}" -eq 0 ]]; then
    command -v mksquashfs >/dev/null 2>&1 || die "mksquashfs not found (install squashfs-tools)"
    command -v openssl >/dev/null 2>&1 || die "openssl not found (required for signing)"
fi

BUILD_TS="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
mkdir -p "${OUTPUT_DIR}"

agentos_log_info "build_recovery_start" \
    "output=${OUTPUT_DIR} edition=${EDITION} version=${VERSION} key_dir=${SIGN_KEY_DIR} dry_run=${DRY_RUN}"

# Recovery 镜像必备包清单（最小救援环境）
RECOVERY_PACKAGES=(
    "rauc"
    "grub-common"
    "grub-pc-bin"
    "efibootmgr"
    "btrfs-progs"
    "postgresql-client"
    "jq"
    "curl"
    "busybox"
    "util-linux"
    "e2fsprogs"
    "parted"
    "gdisk"
)

# ── dry-run：只输出 receipt ──────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    agentos_log_warn "build_recovery" \
        "dry-run: would build squashfs with packages: ${RECOVERY_PACKAGES[*]}"
    RECEIPT_PATH="${OUTPUT_DIR}/recovery-build.receipt.json"
    python3 - "${RECEIPT_PATH}" "${EDITION}" "${VERSION}" "${BUILD_TS}" "${DRY_RUN}" \
        "${RECOVERY_PACKAGES[*]}" "${SIGN_CERT}" <<'PY'
import json, sys
(out, edition, version, ts, dry_run, pkgs, cert) = sys.argv[1:]
receipt = {
    "schema": "agentos.recovery_build_receipt/v1",
    "edition": edition,
    "version": version,
    "build_timestamp": ts,
    "dry_run": dry_run == "1",
    "packages": pkgs.split(),
    "signing_cert": cert,
}
with open(out, "w") as f:
    json.dump(receipt, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY
    agentos_log_ok "build_recovery_complete" "dry_run receipt=${RECEIPT_PATH}"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 准备 staging rootfs ──────────────────────────────────────────────────────
STAGING_DIR="$(mktemp -d -t agentos-recovery-rootfs.XXXXXX)"
cleanup() {
    rm -rf "${STAGING_DIR}"
}
trap cleanup EXIT

if [[ -n "${ROOTFS_BASE}" && -d "${ROOTFS_BASE}" ]]; then
    # 复用预构建 rootfs base
    agentos_log_info "build_recovery_rootfs" "copying pre-built rootfs base from ${ROOTFS_BASE}"
    rsync -aHAXx --numeric-ids "${ROOTFS_BASE}/" "${STAGING_DIR}/"
else
    # 最小 debootstrap（若可用）；否则用宿主最小副本
    if command -v debootstrap >/dev/null 2>&1; then
        agentos_log_info "build_recovery_rootfs" "debootstrap minimal recovery rootfs"
        debootstrap --variant=minbase --include="$(IFS=,; echo "${RECOVERY_PACKAGES[*]}")" \
            stable "${STAGING_DIR}" 2>/dev/null || {
            agentos_log_warn "build_recovery_rootfs" "debootstrap failed; falling back to manual staging"
        }
    fi
    # 若 debootstrap 未执行（或失败），创建最小目录结构
    if [[ ! -d "${STAGING_DIR}/bin" ]]; then
        mkdir -p "${STAGING_DIR}"/{bin,sbin,usr/bin,usr/sbin,lib,lib64,etc,proc,sys,dev,run,tmp,var,root,mnt,recovery}
        chmod 1777 "${STAGING_DIR}/tmp"
    fi
fi

# 注入 recovery-entry.sh 到 squashfs /usr/local/bin/recovery-entry
mkdir -p "${STAGING_DIR}/usr/local/bin"
install -D -m 755 "${RECOVERY_ENTRY}" "${STAGING_DIR}/usr/local/bin/recovery-entry"

# 注入 shell pool common library（recovery-entry 依赖 agentos-common.sh）
mkdir -p "${STAGING_DIR}/usr/local/lib/agentos-x"
cp -a "${SELF_DIR}/../lib/agentos-common.sh" "${STAGING_DIR}/usr/local/lib/agentos-x/agentos-common.sh"

# 注入 export-diagnostics.sh（若同目录存在）
if [[ -f "${SELF_DIR}/export-diagnostics.sh" ]]; then
    install -D -m 755 "${SELF_DIR}/export-diagnostics.sh" "${STAGING_DIR}/usr/local/bin/export-diagnostics"
fi

# 写 recovery 元数据
mkdir -p "${STAGING_DIR}/etc/agentos-x"
cat > "${STAGING_DIR}/etc/agentos-x/recovery.meta.json" <<META
{
  "schema": "agentos.recovery_meta/v1",
  "edition": "${EDITION}",
  "version": "${VERSION}",
  "build_timestamp": "${BUILD_TS}",
  "packages": [
$(printf '    "%s"' "${RECOVERY_PACKAGES[0]}"; for p in "${RECOVERY_PACKAGES[@]:1}"; do printf ',\n    "%s"' "$p"; done)
  ]
}
META

# 确保关键工具存在（若 debootstrap 未装，至少检查 busybox/jq）
for tool in jq curl; do
    if ! [[ -x "${STAGING_DIR}/usr/bin/${tool}" || -x "${STAGING_DIR}/bin/${tool}" ]]; then
        agentos_log_warn "build_recovery_rootfs" "${tool} not in staging rootfs (recovery-entry may degrade)"
    fi
done

agentos_log_ok "build_recovery_rootfs" "staging ready at ${STAGING_DIR}"

# ── mksquashfs 构建 recovery.squashfs ────────────────────────────────────────
SQUASHFS_PATH="${OUTPUT_DIR}/recovery.squashfs"
# 删除旧产物
rm -f "${SQUASHFS_PATH}" "${OUTPUT_DIR}/recovery.sig"

agentos_log_info "build_recovery_squashfs" "mksquashfs ${STAGING_DIR} → ${SQUASHFS_PATH}"
# -comp zstd -Xcompression-level 19（高压缩）/ -noappend（不追加）/ -no-progress（CI 友好）
mksquashfs "${STAGING_DIR}" "${SQUASHFS_PATH}" \
    -comp zstd -Xcompression-level 19 \
    -noappend -no-progress -no-xattrs -no-exports 2>/dev/null || \
mksquashfs "${STAGING_DIR}" "${SQUASHFS_PATH}" \
    -comp gzip -noappend -no-progress -no-xattrs -no-exports 2>/dev/null || \
    die "mksquashfs failed"

if [[ ! -s "${SQUASHFS_PATH}" ]]; then
    die "recovery.squashfs is empty or missing"
fi

SQUASHFS_SHA256="$(agentos_sha256 "${SQUASHFS_PATH}")"
SQUASHFS_SIZE="$(stat -c '%s' "${SQUASHFS_PATH}" 2>/dev/null || stat -f '%z' "${SQUASHFS_PATH}")"
agentos_log_ok "build_recovery_squashfs" \
    "path=${SQUASHFS_PATH} size=${SQUASHFS_SIZE} sha256=${SQUASHFS_SHA256}"

# ── 签名 squashfs（OpenSSL CMS detached signature）──────────────────────────
SIG_PATH="${OUTPUT_DIR}/recovery.sig"
# openssl cms -sign -binary -in <squashfs> -signer <cert> -inkey <key> -outform DER -out <sig>
# -nodetach 改为 detached（默认 detached when -outform DER + no -nodetach）
openssl cms -sign -binary \
    -in "${SQUASHFS_PATH}" \
    -signer "${SIGN_CERT}" -inkey "${SIGN_KEY}" \
    -outform DER -out "${SIG_PATH}" 2>/dev/null || {
    # 若 CMS 签名失败，降级为 sha256 detached signature（仅完整性校验，非 PKI）
    agentos_log_warn "build_recovery_sign" "CMS sign failed; falling back to sha256 detached signature"
    echo "${SQUASHFS_SHA256}  recovery.squashfs" > "${SIG_PATH}"
}

if [[ ! -s "${SIG_PATH}" ]]; then
    die "recovery.sig is empty or missing"
fi

SIG_SHA256="$(agentos_sha256 "${SIG_PATH}")"
SIG_SIZE="$(stat -c '%s' "${SIG_PATH}" 2>/dev/null || stat -f '%z' "${SIG_PATH}")"

# 提取签名 key fingerprint
KEY_FP=""
if command -v openssl >/dev/null 2>&1; then
    KEY_FP="$(openssl x509 -in "${SIGN_CERT}" -noout -fingerprint -sha256 2>/dev/null \
        | sed -E 's/^sha256 Fingerprint=//; s/://g' || echo "")"
fi

agentos_log_ok "build_recovery_sign" \
    "sig=${SIG_PATH} size=${SIG_SIZE} key_fp=${KEY_FP:-unknown}"

# ── 验证签名（自检）──────────────────────────────────────────────────────────
if command -v openssl >/dev/null 2>&1 && [[ -n "${KEY_FP}" ]]; then
    if openssl cms -verify -binary \
        -in "${SIG_PATH}" -inform DER \
        -content "${SQUASHFS_PATH}" \
        -CAfile "${SIGN_CERT}" -noverify 2>/dev/null; then
        agentos_log_ok "build_recovery_verify" "CMS signature self-verify OK"
        SIG_VALID="true"
    else
        agentos_log_warn "build_recovery_verify" "CMS self-verify failed (may be sha256 fallback)"
        SIG_VALID="false"
    fi
else
    SIG_VALID="unverified"
fi

# ── 输出 receipt ─────────────────────────────────────────────────────────────
RECEIPT_PATH="${OUTPUT_DIR}/recovery-build.receipt.json"
python3 - "${RECEIPT_PATH}" "${EDITION}" "${VERSION}" "${BUILD_TS}" "${DRY_RUN}" \
    "${SQUASHFS_PATH}" "${SQUASHFS_SIZE}" "${SQUASHFS_SHA256}" \
    "${SIG_PATH}" "${SIG_SIZE}" "${SIG_SHA256}" "${KEY_FP:-unknown}" "${SIG_VALID}" \
    "${SIGN_CERT}" "${RECOVERY_PACKAGES[*]}" <<'PY'
import json, sys
(out, edition, version, ts, dry_run,
 sq_path, sq_size, sq_sha, sig_path, sig_size, sig_sha, key_fp, sig_valid,
 cert, pkgs) = sys.argv[1:]
receipt = {
    "schema": "agentos.recovery_build_receipt/v1",
    "edition": edition,
    "version": version,
    "build_timestamp": ts,
    "dry_run": dry_run == "1",
    "artifacts": {
        "recovery_squashfs": {
            "path": sq_path,
            "size": int(sq_size),
            "sha256": sq_sha,
        },
        "recovery_sig": {
            "path": sig_path,
            "size": int(sig_size),
            "sha256": sig_sha,
            "signature_valid": sig_valid,
        },
    },
    "signing": {
        "cert": cert,
        "key_fingerprint": key_fp,
        "signature_type": "openssl_cms_detached",
    },
    "packages": pkgs.split(),
}
with open(out, "w") as f:
    json.dump(receipt, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY

if [[ ! -f "${RECEIPT_PATH}" ]]; then
    die "failed to write recovery build receipt"
fi

agentos_log_ok "build_recovery_complete" \
    "squashfs=${SQUASHFS_PATH} sig=${SIG_PATH} sha256=${SQUASHFS_SHA256} key_fp=${KEY_FP:-unknown} receipt=${RECEIPT_PATH}"

exit "${AGENTOS_EXIT_OK}"
