#!/usr/bin/env bash
# system-compose lib — 生成 provenance receipt（JSON）
#
# 记录装配过程的完整溯源：
#   source_sha、composition.lock.json 内容、package_pins.json digest、
#   rootfs_digest、boot_digest、sbom_digest、builder_identity、build_timestamp、
#   所有输入文件的 hash
#
# 输出：provenance.json
#
# 此文件由 compose-rootfs.sh source（亦可被直接执行）；自 sourcing agentos-common.sh。
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/../../lib/agentos-common.sh"

# generate_provenance <lock> <pins> <output-dir> \
#                     <rootfs_digest> <boot_digest> <sbom_digest>
generate_provenance() {
    local lock="$1" pins="$2" output_dir="$3"
    local rootfs_digest="$4" boot_digest="$5" sbom_digest="$6"

    local provenance_path="${output_dir}/provenance.json"
    local inputs_json="${output_dir}/assemble.inputs.json"

    local lock_source_sha lock_builder lock_ts lock_pkg_pins_digest
    lock_source_sha="$(agentos_composition_get "${lock}" '.source_sha')"
    lock_builder="$(agentos_composition_get "${lock}" '.builder_identity')"
    lock_ts="$(agentos_composition_get "${lock}" '.build_timestamp')"
    lock_pkg_pins_digest="$(agentos_composition_get "${lock}" '.package_pins_digest')"

    # 计算所有输入文件的 hash
    local lock_hash pins_hash inputs_hash
    lock_hash="sha256:$(agentos_sha256 "${lock}")"
    pins_hash="sha256:$(agentos_sha256 "${pins}")"
    inputs_hash="sha256:"
    if [[ -f "${inputs_json}" ]]; then
        inputs_hash="sha256:$(agentos_sha256 "${inputs_json}")"
    fi

    # rootfs/boot 产物 hash（若存在）
    local rootfs_img="${output_dir}/rootfs.ext4"
    local rootfs_artifact_hash="sha256:"
    if [[ -f "${rootfs_img}" ]]; then
        rootfs_artifact_hash="sha256:$(agentos_sha256 "${rootfs_img}")"
    fi
    local sbom_path="${output_dir}/sbom.spdx.json"
    local sbom_artifact_hash="sha256:"
    if [[ -f "${sbom_path}" ]]; then
        sbom_artifact_hash="sha256:$(agentos_sha256 "${sbom_path}")"
    fi

    agentos_log_info "generate_provenance_start" \
        "source_sha=${lock_source_sha} rootfs=${rootfs_digest} sbom=${sbom_digest}"

    # 读取 composition.lock.json 全文（嵌入 receipt）
    local lock_content
    lock_content="$(jq -c '.' "${lock}")"

    # 读取 assemble.inputs.json（若不存在则空数组）
    local inputs_content
    if [[ -f "${inputs_json}" ]]; then
        inputs_content="$(jq -c '.' "${inputs_json}" 2>/dev/null || echo '[]')"
    else
        inputs_content="[]"
    fi

    python3 - "${provenance_path}" "${lock_source_sha}" "${lock_builder}" "${lock_ts}" \
        "${lock_pkg_pins_digest}" "${lock_hash}" "${pins_hash}" "${inputs_hash}" \
        "${rootfs_digest}" "${boot_digest}" "${sbom_digest}" \
        "${rootfs_artifact_hash}" "${sbom_artifact_hash}" \
        "${lock_content}" "${inputs_content}" <<'PY'
import json, sys

(out_path, source_sha, builder, ts, lock_pkg_pins_digest,
 lock_hash, pins_hash, inputs_hash,
 rootfs_digest, boot_digest, sbom_digest,
 rootfs_artifact_hash, sbom_artifact_hash,
 lock_content, inputs_content) = sys.argv[1:]

receipt = {
    "schema": "agentos.system_compose.provenance/v1",
    "source_sha": source_sha,
    "builder_identity": builder,
    "build_timestamp": ts,
    "composition_lock": json.loads(lock_content),
    "composition_lock_digest": lock_hash,
    "package_pins_digest_declared": lock_pkg_pins_digest,
    "package_pins_file_digest": pins_hash,
    "assemble_inputs_digest": inputs_hash,
    "rootfs_digest": rootfs_digest,
    "boot_digest": boot_digest,
    "sbom_digest": sbom_digest,
    "rootfs_artifact_digest": rootfs_artifact_hash,
    "sbom_artifact_digest": sbom_artifact_hash,
    "assemble_inputs": json.loads(inputs_content),
    "dual_track": {
        "no_ota_tar_reapply": True,
        "same_source_rootfs": True,
        "tracks": ["ota-input", "iso-input"]
    }
}

with open(out_path, "w") as f:
    json.dump(receipt, f, indent=2, sort_keys=True)
print(f"OK: wrote {out_path}")
PY

    if [[ ! -f "${provenance_path}" ]]; then
        agentos_log_error "generate_provenance" "failed to write provenance.json"
        return "${AGENTOS_EXIT_UNKNOWN}"
    fi

    local provenance_digest
    provenance_digest="sha256:$(agentos_sha256 "${provenance_path}")"
    agentos_log_ok "generate_provenance" \
        "provenance_digest=${provenance_digest} path=${provenance_path}"

    return "${AGENTOS_EXIT_OK}"
}
