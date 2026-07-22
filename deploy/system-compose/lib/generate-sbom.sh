#!/usr/bin/env bash
# system-compose lib — 生成 SPDX JSON SBOM
#
# 生成 SPDX 2.3 JSON 格式 SBOM，包含：
#   - 所有 package_pins.json 中的包（作为 packages[]）
#   - source_sha、builder_identity、build_timestamp（作为 creationInfo）
# 输出：sbom.spdx.json
# 导出：SBOM_DIGEST  SBOM_PATH
#
# 此文件由 compose-rootfs.sh source（亦可被直接执行）；自 sourcing agentos-common.sh。
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/../../lib/agentos-common.sh"

# generate_sbom <lock> <pins> <output-dir>
generate_sbom() {
    local lock="$1" pins="$2" output_dir="$3"
    SBOM_DIGEST=""
    SBOM_PATH="${output_dir}/sbom.spdx.json"

    local lock_source_sha lock_builder lock_ts lock_sbom_digest
    local lock_edition lock_arch
    lock_source_sha="$(agentos_composition_get "${lock}" '.source_sha')"
    lock_builder="$(agentos_composition_get "${lock}" '.builder_identity')"
    lock_ts="$(agentos_composition_get "${lock}" '.build_timestamp')"
    lock_sbom_digest="$(agentos_composition_get "${lock}" '.sbom_digest')"
    lock_edition="$(agentos_composition_get "${lock}" '.edition')"
    lock_arch="$(agentos_composition_get "${lock}" '.arch')"

    agentos_log_info "generate_sbom_start" \
        "source_sha=${lock_source_sha} builder=${lock_builder} ts=${lock_ts}"

    # 用 jq + python3 把 package_pins.json 的 packages[] 映射为 SPDX packages[]
    # SPDX 2.3 JSON: packages[].{name,versionInfo,downloadLocation,licenseConcluded,checksums}
    python3 - "${pins}" "${SBOM_PATH}" "${lock_source_sha}" "${lock_builder}" "${lock_ts}" \
        "${lock_edition}" "${lock_arch}" <<'PY'
import json, sys, hashlib, datetime

pins_path, out_path, source_sha, builder, ts, edition, arch = sys.argv[1:8]

with open(pins_path) as f:
    pins = json.load(f)

pkgs = pins.get("packages", []) or []
spdx_packages = []
for p in pkgs:
    name = p.get("name", "")
    version = p.get("version", "")
    src = p.get("source", {}) or {}
    src_type = src.get("type", "")
    if src_type == "forgejo_pool":
        dl = f"forgejo://{src.get('repo','')}/{src.get('object_key','')}"
    elif src_type == "r2_object":
        dl = f"r2://{src.get('bucket','')}/{src.get('key','')}"
    else:
        dl = "NOASSERTION"
    digest = p.get("digest", "") or ""
    sha256_hex = digest.split("sha256:", 1)[1] if digest.startswith("sha256:") else ""
    checksums = [{"algorithm": "SHA256", "checksumValue": sha256_hex}] if sha256_hex else []
    spdx_packages.append({
        "name": name,
        "SPDXID": f"SPDXRef-Package-{abs(hash(name))}",
        "versionInfo": version,
        "downloadLocation": dl,
        "filesAnalyzed": False,
        "licenseConcluded": p.get("license", "NOASSERTION") or "NOASSERTION",
        "licenseDeclared": p.get("license", "NOASSERTION") or "NOASSERTION",
        "copyrightText": "NOASSERTION",
        "checksums": checksums,
        "supplier": "Organization: AgentOS X",
        "externalRefs": [
            {
                "referenceCategory": "PACKAGE-MANAGER",
                "referenceType": "purl",
                "referenceLocator": f"pkg:deb/{name}@{version}?arch={arch}"
            }
        ] if name else []
    })

# 源代码包：agentos-x 仓库
spdx_packages.append({
    "name": "agentos-x-source",
    "SPDXID": "SPDXRef-Source-agentos-x",
    "versionInfo": source_sha,
    "downloadLocation": "git+https://forgejo/agentnet/agentos-x.git@" + source_sha,
    "filesAnalyzed": False,
    "licenseConcluded": "NOASSERTION",
    "licenseDeclared": "NOASSERTION",
    "copyrightText": "NOASSERTION",
    "checksums": [{"algorithm": "SHA256", "checksumValue": source_sha}] if len(source_sha) == 64 else [],
    "supplier": "Organization: AgentOS X"
})

doc = {
    "spdxVersion": "SPDX-2.3",
    "dataLicense": "CC0-1.0",
    "SPDXID": "SPDXRef-DOCUMENT",
    "name": f"agentos-x-{edition}-{arch}",
    "documentNamespace": f"https://agentos-x/spdx/{edition}-{arch}-{source_sha}",
    "creationInfo": {
        "created": ts,
        "creators": [
            "Tool: agentos-x system-compose assemble-rootfs",
            f"Organization: AgentOS X (builder={builder})"
        ],
        "licenseListVersion": "3.21"
    },
    "packages": spdx_packages,
    "relationships": [
        {
            "spdxElementId": "SPDXRef-DOCUMENT",
            "relationshipType": "DESCRIBES",
            "relatedSpdxElement": "SPDXRef-Source-agentos-x"
        }
    ]
}

with open(out_path, "w") as f:
    json.dump(doc, f, indent=2, sort_keys=True)
print(f"OK: wrote {out_path} packages={len(spdx_packages)}")
PY

    if [[ ! -f "${SBOM_PATH}" ]]; then
        agentos_log_error "generate_sbom" "failed to write sbom.spdx.json"
        return "${AGENTOS_EXIT_UNKNOWN}"
    fi

    SBOM_DIGEST="sha256:$(agentos_sha256 "${SBOM_PATH}")"
    agentos_log_ok "generate_sbom" "sbom_digest=${SBOM_DIGEST} path=${SBOM_PATH}"

    # 若 lock 已声明 sbom_digest，交叉校验（声明值用于装配器复现性校验）
    if [[ -n "${lock_sbom_digest}" && "${lock_sbom_digest}" != "null" ]]; then
        if [[ "${SBOM_DIGEST}" != "${lock_sbom_digest}" ]]; then
            agentos_log_warn "generate_sbom" \
                "sbom_digest=${SBOM_DIGEST} != lock sbom_digest=${lock_sbom_digest} (lock value is target; fresh build may differ until pinned)"
        fi
    fi

    return "${AGENTOS_EXIT_OK}"
}
