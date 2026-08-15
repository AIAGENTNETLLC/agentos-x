#!/usr/bin/env bash
# ═════════════════════════════════════════════════════════════════════════
# DEPRECATED (v2.2 · 2026-07-26)
# RAUC 槽位管理方案已废弃，改单槽位 + btrfs 快照 + recovery 分区。
# 本文件保留仅为考古/回滚参考，新发版/MR 不得在新代码路径中引用。
# Legacy RAUC helper. Current path is single-slot + recovery.
# ═════════════════════════════════════════════════════════════════════════
# AgentOS X — RAUC bundle 打包入口（shell 池脚本）
#
# 全栈原子 OTA 的内层打包：把 system-compose 产出的 ota-input/ 组装成
# .raucb bundle，并交由 RAUC 做 X.509/CMS 内层签名。
#
# 两层签名信任链（见 health-contract.json::signing_trust）：
#   外层（channel manifest）— Ed25519，复用 crates/product-agentx/src/ota_verify.rs
#   内层（RAUC bundle）     — X.509 CMS，本脚本调用 rauc bundle 签发
#   两层 trust store 相互独立（independent_trust_store=true）。
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/分区大小，均通过参数或 composition.lock.json 注入
#   - 退出码使用 AGENTOS_EXIT_* 常量（对齐 agentos-update-core::UpdateErrorCode）
#   - 结构化日志走 agentos_log_*
#   - bundle 内 MUST 含：rootfs.ext4 + composition.lock.json + health-contract.json
#                       + sbom.spdx.json + provenance.json + manifest.raucm
#   - 可选含：bootloader.efi / firmware / migrations/ / track.json
#
# 用法：
#   create-bundle.sh \
#     --input-dir <composer ota-input/> \
#     --output <bundle.raucb> \
#     --key-dir <RAUC key/cert dir> \
#     --manifest-template <manifest.raucm.tmpl> \
#     [--data-schema-from <N>] \
#     [--migration-id <id>] \
#     [--rollback-safe <bool>] \
#     [--ota-ver <version>]
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

SELF_DIR="$(cd "$(dirname "$0")" && pwd)"

# ── 参数解析 ─────────────────────────────────────────────────────────────────
INPUT_DIR=""
OUTPUT=""
KEY_DIR=""
MANIFEST_TEMPLATE=""
DATA_SCHEMA_FROM=""
MIGRATION_ID=""
ROLLBACK_SAFE="true"
OTA_VER=""

usage() {
    cat >&2 <<USAGE
Usage: create-bundle.sh --input-dir <composer ota-input/> \\
  --output <bundle.raucb> --key-dir <RAUC key/cert dir> \\
  --manifest-template <manifest.raucm.tmpl>
  [--data-schema-from <N>] [--migration-id <id>]
  [--rollback-safe <bool>] [--ota-ver <version>]

Required:
  --input-dir          system-compose ota-input/ output directory
  --output             output .raucb bundle path
  --key-dir            directory containing rauc-cert.pem + rauc-key.pem
  --manifest-template  manifest.raucm.tmpl path

Optional:
  --data-schema-from   running system data schema version (default: lock or to-1)
  --migration-id       migration identifier (default: mig-<from>-<to>)
  --rollback-safe      bool, default true
  --ota-ver            OTA version string (default: derived from lock)
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --input-dir)         INPUT_DIR="$2"; shift 2;;
        --output)            OUTPUT="$2"; shift 2;;
        --key-dir)           KEY_DIR="$2"; shift 2;;
        --manifest-template) MANIFEST_TEMPLATE="$2"; shift 2;;
        --data-schema-from)  DATA_SCHEMA_FROM="$2"; shift 2;;
        --migration-id)      MIGRATION_ID="$2"; shift 2;;
        --rollback-safe)     ROLLBACK_SAFE="$2"; shift 2;;
        --ota-ver)           OTA_VER="$2"; shift 2;;
        -h|--help)           usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "create_bundle_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

require_arg() {
    local name="$1" val="$2"
    if [[ -z "${val}" ]]; then
        agentos_log_error "create_bundle_arg" "missing required argument: --${name}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi
}
require_arg "input-dir"         "${INPUT_DIR}"
require_arg "output"            "${OUTPUT}"
require_arg "key-dir"           "${KEY_DIR}"
require_arg "manifest-template" "${MANIFEST_TEMPLATE}"

# ── 输入校验 ─────────────────────────────────────────────────────────────────
if [[ ! -d "${INPUT_DIR}" ]]; then
    agentos_log_error "create_bundle_input" "input-dir not found: ${INPUT_DIR}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
if [[ ! -f "${MANIFEST_TEMPLATE}" ]]; then
    agentos_log_error "create_bundle_template" "manifest template not found: ${MANIFEST_TEMPLATE}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

# 必填产物
LOCK_FILE="${INPUT_DIR}/composition.lock.json"
ROOTFS_FILE="${INPUT_DIR}/rootfs.ext4"
HEALTH_FILE="${INPUT_DIR}/health-contract.json"
SBOM_FILE="${INPUT_DIR}/sbom.spdx.json"
PROVENANCE_FILE="${INPUT_DIR}/provenance.json"

# rootfs.ext4 或 rootfs.ext4.tar 任一存在即可（system-compose 双形式）
ROOTFS_ARTIFACT=""
if [[ -f "${ROOTFS_FILE}" ]]; then
    ROOTFS_ARTIFACT="${ROOTFS_FILE}"
elif [[ -f "${INPUT_DIR}/rootfs.ext4.tar" ]]; then
    ROOTFS_ARTIFACT="${INPUT_DIR}/rootfs.ext4.tar"
fi
if [[ -z "${ROOTFS_ARTIFACT}" ]]; then
    agentos_log_error "create_bundle_input" "rootfs.ext4 not found in ${INPUT_DIR}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

for f in "${LOCK_FILE}" "${HEALTH_FILE}" "${SBOM_FILE}" "${PROVENANCE_FILE}"; do
    if [[ ! -f "${f}" ]]; then
        agentos_log_error "create_bundle_input" "required artifact missing: ${f}"
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi
done

# RAUC key/cert
RAUC_CERT="${KEY_DIR}/rauc-cert.pem"
RAUC_KEY="${KEY_DIR}/rauc-key.pem"
if [[ ! -f "${RAUC_CERT}" || ! -f "${RAUC_KEY}" ]]; then
    agentos_log_error "create_bundle_key" \
        "rauc-cert.pem or rauc-key.pem missing in ${KEY_DIR}"
    exit "${AGENTOS_EXIT_BUNDLE_SIG}"
fi

agentos_log_info "create_bundle_start" \
    "input=${INPUT_DIR} output=${OUTPUT} key_dir=${KEY_DIR}"

# ── 读取 composition.lock.json ───────────────────────────────────────────────
LOCK_EDITION="$(agentos_composition_get "${LOCK_FILE}" '.edition')"
LOCK_ARCH="$(agentos_composition_get "${LOCK_FILE}" '.arch')"
LOCK_HARDWARE_CLASS="$(agentos_composition_get "${LOCK_FILE}" '.hardware_class')"
LOCK_SOURCE_SHA="$(agentos_composition_get "${LOCK_FILE}" '.source_sha')"
LOCK_BUILD_TS="$(agentos_composition_get "${LOCK_FILE}" '.build_timestamp')"
LOCK_DATA_SCHEMA_TO="$(agentos_composition_get "${LOCK_FILE}" '.data_schema_to')"

if [[ -z "${LOCK_EDITION}" || "${LOCK_EDITION}" == "null" ]]; then
    agentos_log_error "create_bundle_lock" "composition.lock.json missing edition"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

# data_schema_from：CLI > lock（若有）> to-1
if [[ -z "${DATA_SCHEMA_FROM}" ]]; then
    local_from="$(agentos_composition_get "${LOCK_FILE}" '.data_schema_from // empty')"
    if [[ -n "${local_from}" && "${local_from}" != "null" ]]; then
        DATA_SCHEMA_FROM="${local_from}"
    elif [[ "${LOCK_DATA_SCHEMA_TO}" =~ ^[0-9]+$ && "${LOCK_DATA_SCHEMA_TO}" -gt 0 ]]; then
        DATA_SCHEMA_FROM=$(( LOCK_DATA_SCHEMA_TO - 1 ))
    else
        DATA_SCHEMA_FROM="0"
    fi
fi

# migration_id：CLI > 派生
if [[ -z "${MIGRATION_ID}" ]]; then
    MIGRATION_ID="mig-${DATA_SCHEMA_FROM}-${LOCK_DATA_SCHEMA_TO}"
fi

# ota_ver：CLI > 派生（source_sha 短 + build_ts）
if [[ -z "${OTA_VER}" ]]; then
    OTA_VER="${LOCK_SOURCE_SHA:0:12}+${LOCK_BUILD_TS}"
fi

agentos_log_ok "create_bundle_lock_read" \
    "edition=${LOCK_EDITION} arch=${LOCK_ARCH} hw=${LOCK_HARDWARE_CLASS} schema=${DATA_SCHEMA_FROM}->${LOCK_DATA_SCHEMA_TO}"

# ── 计算 rootfs / bootloader sha256 + size ───────────────────────────────────
ROOTFS_SHA256="$(agentos_sha256 "${ROOTFS_ARTIFACT}")"
ROOTFS_SIZE="$(stat -c '%s' "${ROOTFS_ARTIFACT}" 2>/dev/null || stat -f '%z' "${ROOTFS_ARTIFACT}")"

# bootloader.efi 可选
BOOTLOADER_ARTIFACT=""
BOOTLOADER_SHA256=""
BOOTLOADER_SIZE=""
if [[ -f "${INPUT_DIR}/boot/bootloader.efi" ]]; then
    BOOTLOADER_ARTIFACT="${INPUT_DIR}/boot/bootloader.efi"
elif [[ -f "${INPUT_DIR}/bootloader.efi" ]]; then
    BOOTLOADER_ARTIFACT="${INPUT_DIR}/bootloader.efi"
fi
if [[ -n "${BOOTLOADER_ARTIFACT}" ]]; then
    BOOTLOADER_SHA256="$(agentos_sha256 "${BOOTLOADER_ARTIFACT}")"
    BOOTLOADER_SIZE="$(stat -c '%s' "${BOOTLOADER_ARTIFACT}" 2>/dev/null || stat -f '%z' "${BOOTLOADER_ARTIFACT}")"
fi

# hardware firmware 可选（不进 manifest 模板的 image slot，但进 bundle 内保留）
FIRMWARE_FILES=()
while IFS= read -r -d '' fw; do
    FIRMWARE_FILES+=("$fw")
done < <(find "${INPUT_DIR}" -maxdepth 2 -type f \
    \( -name '*.firmware.bin' -o -name 'firmware-*.bin' \) -print0 2>/dev/null || true)

# migrations/ 可选
MIGRATIONS_DIR=""
if [[ -d "${INPUT_DIR}/migrations" ]]; then
    MIGRATIONS_DIR="${INPUT_DIR}/migrations"
fi

# track.json（system-compose 同源双轨标记，可选随 bundle 保留）
TRACK_FILE=""
if [[ -f "${INPUT_DIR}/track.json" ]]; then
    TRACK_FILE="${INPUT_DIR}/track.json"
fi

# ── 组装 staging 目录 ────────────────────────────────────────────────────────
STAGING_DIR="$(mktemp -d -t agentos-rauc-bundle.XXXXXX)"
cleanup() {
    rm -rf "${STAGING_DIR}"
}
trap cleanup EXIT

# rootfs（RAUC manifest filename=rootfs.ext4，staging 内统一此名）
if [[ -f "${ROOTFS_FILE}" ]]; then
    cp -a "${ROOTFS_FILE}" "${STAGING_DIR}/rootfs.ext4"
else
    # rootfs.ext4.tar 形式：RAUC 需要 rootfs.ext4，这里保留原名并补 .ext4 软链
    cp -a "${ROOTFS_ARTIFACT}" "${STAGING_DIR}/rootfs.ext4.tar"
    ln -s rootfs.ext4.tar "${STAGING_DIR}/rootfs.ext4"
fi

# bootloader
if [[ -n "${BOOTLOADER_ARTIFACT}" ]]; then
    cp -a "${BOOTLOADER_ARTIFACT}" "${STAGING_DIR}/bootloader.efi"
fi

# composition.lock.json / health-contract.json / sbom / provenance
cp -a "${LOCK_FILE}"         "${STAGING_DIR}/composition.lock.json"
cp -a "${HEALTH_FILE}"       "${STAGING_DIR}/health-contract.json"
cp -a "${SBOM_FILE}"         "${STAGING_DIR}/sbom.spdx.json"
cp -a "${PROVENANCE_FILE}"   "${STAGING_DIR}/provenance.json"

# package_pins.json（若存在，溯源保留）
if [[ -f "${INPUT_DIR}/package_pins.json" ]]; then
    cp -a "${INPUT_DIR}/package_pins.json" "${STAGING_DIR}/package_pins.json"
fi

# firmware
for fw in "${FIRMWARE_FILES[@]:-}"; do
    [[ -z "${fw}" ]] && continue
    cp -a "${fw}" "${STAGING_DIR}/$(basename "${fw}")"
done

# migrations/
if [[ -n "${MIGRATIONS_DIR}" ]]; then
    mkdir -p "${STAGING_DIR}/migrations"
    cp -a "${MIGRATIONS_DIR}/." "${STAGING_DIR}/migrations/"
fi

# track.json
if [[ -n "${TRACK_FILE}" ]]; then
    cp -a "${TRACK_FILE}" "${STAGING_DIR}/track.json"
fi

# ── 渲染 manifest.raucm（实例化模板变量）──────────────────────────────────────
MANIFEST_OUT="${STAGING_DIR}/manifest.raucm"
python3 - "${MANIFEST_TEMPLATE}" "${MANIFEST_OUT}" \
    "${LOCK_EDITION}" "${LOCK_ARCH}" "${LOCK_HARDWARE_CLASS}" \
    "${OTA_VER}" \
    "${ROOTFS_SHA256}" "${ROOTFS_SIZE}" \
    "${BOOTLOADER_SHA256}" "${BOOTLOADER_SIZE}" \
    "${DATA_SCHEMA_FROM}" "${LOCK_DATA_SCHEMA_TO}" \
    "${MIGRATION_ID}" "${ROLLBACK_SAFE}" <<'PY'
import sys

(template_path, out_path,
 edition, arch, hardware_class,
 ota_ver,
 rootfs_sha256, rootfs_size,
 bootloader_sha256, bootloader_size,
 data_schema_from, data_schema_to,
 migration_id, rollback_safe) = sys.argv[1:]

with open(template_path) as f:
    tmpl = f.read()

mapping = {
    "${edition}":             edition,
    "${arch}":                arch,
    "${hardware_class}":      hardware_class,
    "${ota_ver}":             ota_ver,
    "${rootfs_sha256}":       rootfs_sha256,
    "${rootfs_size}":         rootfs_size,
    "${bootloader_sha256}":   bootloader_sha256,
    "${bootloader_size}":     bootloader_size,
    "${data_schema_from}":    data_schema_from,
    "${data_schema_to}":      data_schema_to,
    "${migration_id}":        migration_id,
    "${rollback_safe}":       rollback_safe,
}

rendered = tmpl
for k, v in mapping.items():
    rendered = rendered.replace(k, v)

with open(out_path, "w") as f:
    f.write(rendered)
print(f"OK: rendered {out_path}")
PY

if [[ ! -f "${MANIFEST_OUT}" ]]; then
    agentos_log_error "create_bundle_manifest" "failed to render manifest.raucm"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

MANIFEST_SHA256="$(agentos_sha256 "${MANIFEST_OUT}")"
agentos_log_ok "create_bundle_manifest" \
    "manifest_sha256=${MANIFEST_SHA256} rootfs_sha256=${ROOTFS_SHA256}"

# ── 调用 rauc bundle 创建 .raucb（不存在则 dry-run 日志）────────────────────────
BUNDLE_OUTPUT_DIR="$(cd "$(dirname "${OUTPUT}")" && pwd)"
BUNDLE_BASENAME="$(basename "${OUTPUT}")"
mkdir -p "${BUNDLE_OUTPUT_DIR}"

# 提取签名 key id（cert SHA256 fingerprint）
KEY_ID=""
if command -v openssl >/dev/null 2>&1; then
    KEY_ID="$(openssl x509 -in "${RAUC_CERT}" -noout -fingerprint -sha256 2>/dev/null \
        | sed -E 's/^sha256 Fingerprint=//; s/://g' || echo "")"
fi
if [[ -z "${KEY_ID}" ]]; then
    KEY_ID="unknown"
fi

SIGNING_TS="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

RAUC_AVAILABLE=0
if command -v rauc >/dev/null 2>&1; then
    RAUC_AVAILABLE=1
fi

BUNDLE_SIGNED="false"
if [[ "${RAUC_AVAILABLE}" -eq 1 ]]; then
    agentos_log_info "create_bundle_rauc" "rauc bundle signing enabled"
    # rauc bundle --cert --key <input-dir> <output.raucb>
    if rauc bundle --cert="${RAUC_CERT}" --key="${RAUC_KEY}" \
        "${STAGING_DIR}" "${OUTPUT}" 2>"${STAGING_DIR}/rauc.stderr"; then
        BUNDLE_SIGNED="true"
        agentos_log_ok "create_bundle_rauc" \
            "bundle signed path=${OUTPUT} key_id=${KEY_ID}"
    else
        agentos_log_error "create_bundle_rauc" \
            "rauc bundle failed; see ${STAGING_DIR}/rauc.stderr"
        cat "${STAGING_DIR}/rauc.stderr" >&2 || true
        exit "${AGENTOS_EXIT_BUNDLE_SIG}"
    fi
else
    # dry-run：rauc 不存在，把 staging 目录打包成未签名 tarball 占位 + 日志
    agentos_log_warn "create_bundle_rauc" \
        "rauc binary not found; producing dry-run unsigned placeholder at ${OUTPUT}.dry-run.tar"
    tar -cf "${OUTPUT}.dry-run.tar" -C "${STAGING_DIR}" .
    # OUTPUT 本身不产出（dry-run 模式下 receipt 标 dry_run=true）
    OUTPUT="${OUTPUT}.dry-run.tar"
    agentos_log_warn "create_bundle_rauc" \
        "dry-run placeholder written; real .raucb requires rauc + signing key"
fi

# ── 计算 bundle sha256 + size ────────────────────────────────────────────────
if [[ ! -f "${OUTPUT}" ]]; then
    agentos_log_error "create_bundle_output" "bundle output not produced: ${OUTPUT}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
BUNDLE_SHA256="$(agentos_sha256 "${OUTPUT}")"
BUNDLE_SIZE="$(stat -c '%s' "${OUTPUT}" 2>/dev/null || stat -f '%z' "${OUTPUT}")"

# ── 输出 bundle receipt（JSON）─────────────────────────────────────────────────
RECEIPT_PATH="${OUTPUT}.receipt.json"
python3 - "${RECEIPT_PATH}" \
    "${OUTPUT}" "${BUNDLE_SIZE}" "${BUNDLE_SHA256}" \
    "${MANIFEST_SHA256}" "${KEY_ID}" "${SIGNING_TS}" \
    "${BUNDLE_SIGNED}" "${RAUC_AVAILABLE}" \
    "${LOCK_EDITION}" "${LOCK_ARCH}" "${LOCK_HARDWARE_CLASS}" \
    "${OTA_VER}" \
    "${ROOTFS_SHA256}" "${ROOTFS_SIZE}" \
    "${BOOTLOADER_SHA256}" "${BOOTLOADER_SIZE}" \
    "${DATA_SCHEMA_FROM}" "${LOCK_DATA_SCHEMA_TO}" \
    "${MIGRATION_ID}" "${ROLLBACK_SAFE}" <<'PY'
import json, os, sys

(out_path, bundle_path, bundle_size, bundle_sha256,
 manifest_sha256, key_id, signing_ts,
 bundle_signed, rauc_available,
 edition, arch, hardware_class, ota_ver,
 rootfs_sha256, rootfs_size,
 bootloader_sha256, bootloader_size,
 data_schema_from, data_schema_to,
 migration_id, rollback_safe) = sys.argv[1:]

receipt = {
    "schema": "agentos.rauc.bundle_receipt/v1",
    "bundle": {
        "path": bundle_path,
        "size": int(bundle_size),
        "sha256": bundle_sha256,
        "signed": bundle_signed == "true",
        "dry_run": rauc_available != "1",
    },
    "manifest": {
        "sha256": manifest_sha256,
        "template": "manifest.raucm.tmpl",
    },
    "signing": {
        "key_id": key_id,
        "cert": "rauc-cert.pem",
        "signing_timestamp": signing_ts,
        "layer": "inner_rauc_x509_cms",
    },
    "compatibility": {
        "edition": edition,
        "arch": arch,
        "hardware_class": hardware_class,
        "ota_version": ota_ver,
    },
    "images": {
        "rootfs": {
            "filename": "rootfs.ext4",
            "sha256": rootfs_sha256,
            "size": int(rootfs_size),
        },
    },
    "agentos_extension": {
        "composition_lock": "composition.lock.json",
        "health_contract": "health-contract.json",
        "sbom": "sbom.spdx.json",
        "provenance": "provenance.json",
        "data_schema_from": int(data_schema_from),
        "data_schema_to": int(data_schema_to),
        "migration_id": migration_id,
        "rollback_safe": rollback_safe == "true",
    },
}
if bootloader_sha256:
    receipt["images"]["bootloader"] = {
        "filename": "bootloader.efi",
        "sha256": bootloader_sha256,
        "size": int(bootloader_size),
        "hooks": "pre-install",
    }

with open(out_path, "w") as f:
    json.dump(receipt, f, indent=2, sort_keys=True)
print(f"OK: wrote {out_path}")
PY

if [[ ! -f "${RECEIPT_PATH}" ]]; then
    agentos_log_error "create_bundle_receipt" "failed to write bundle receipt"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "create_bundle_complete" \
    "bundle=${OUTPUT} sha256=${BUNDLE_SHA256} size=${BUNDLE_SIZE} signed=${BUNDLE_SIGNED} key_id=${KEY_ID} receipt=${RECEIPT_PATH}"

exit "${AGENTOS_EXIT_OK}"
