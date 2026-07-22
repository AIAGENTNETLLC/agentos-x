#!/usr/bin/env bash
# system-compose lib — 同源双轨输出
#
# 同一 composition.lock.json 同时产出两个输出目录：
#   output/ota-input/  — rootfs.ext4 + boot artifacts + composition.lock.json +
#                        migrations/ + health-contract.json + SBOM + provenance
#                        （供 RAUC bundle 打包）
#   output/iso-input/  — rootfs.ext4 + boot artifacts + composition.lock.json +
#                        install-to-disk.sh + SBOM + provenance
#                        （供 ISO 烤盘）
#
# 铁律：
#   - 两个输出目录的 rootfs.ext4 digest MUST 一致（同源）
#   - no_ota_tar_reapply=true：ISO 输出不得包含 OTA tar 解包步骤
#
# 此文件由 compose-rootfs.sh source（亦可被直接执行）；自 sourcing agentos-common.sh。
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/../../lib/agentos-common.sh"

# prepare_outputs <edition> <lock> <pins> <output-dir> <source-dir>
prepare_outputs() {
    local edition="$1" lock="$2" pins="$3" output_dir="$4" source_dir="$5"

    local ota_dir="${output_dir}/ota-input"
    local iso_dir="${output_dir}/iso-input"
    rm -rf "${ota_dir}" "${iso_dir}"
    mkdir -p "${ota_dir}" "${iso_dir}"

    local rootfs_img="${output_dir}/rootfs.ext4"
    local boot_dir="${output_dir}/boot"
    local sbom_path="${output_dir}/sbom.spdx.json"
    local provenance_path="${output_dir}/provenance.json"

    # ── 校验核心产物存在 ──────────────────────────────────────────────────────
    local have_rootfs=0
    if [[ -f "${rootfs_img}" ]]; then
        have_rootfs=1
    elif [[ -f "${rootfs_img}.tar" ]]; then
        have_rootfs=1
    fi
    if [[ "${have_rootfs}" -eq 0 ]]; then
        agentos_log_error "prepare_outputs" "rootfs.ext4 not found in ${output_dir}"
        return "${AGENTOS_EXIT_UNKNOWN}"
    fi
    if [[ ! -d "${boot_dir}" ]]; then
        agentos_log_error "prepare_outputs" "boot dir not found: ${boot_dir}"
        return "${AGENTOS_EXIT_UNKNOWN}"
    fi
    if [[ ! -f "${sbom_path}" ]]; then
        agentos_log_error "prepare_outputs" "sbom not found: ${sbom_path}"
        return "${AGENTOS_EXIT_UNKNOWN}"
    fi
    if [[ ! -f "${provenance_path}" ]]; then
        agentos_log_error "prepare_outputs" "provenance not found: ${provenance_path}"
        return "${AGENTOS_EXIT_UNKNOWN}"
    fi

    # ── 计算源 rootfs digest（双轨一致性基准）──────────────────────────────────
    local source_rootfs_digest=""
    if [[ -f "${rootfs_img}" ]]; then
        source_rootfs_digest="sha256:$(agentos_sha256 "${rootfs_img}")"
    elif [[ -f "${rootfs_img}.tar" ]]; then
        source_rootfs_digest="sha256:$(agentos_sha256 "${rootfs_img}.tar")"
    fi
    agentos_log_info "prepare_outputs" \
        "source rootfs digest=${source_rootfs_digest}"

    # ── 共享文件复制助手 ──────────────────────────────────────────────────────
    _sc_copy_common() {
        local dest="$1"
        # rootfs.ext4（硬链接优先，保留同源 digest）
        if [[ -f "${rootfs_img}" ]]; then
            cp -a "${rootfs_img}" "${dest}/rootfs.ext4"
        elif [[ -f "${rootfs_img}.tar" ]]; then
            cp -a "${rootfs_img}.tar" "${dest}/rootfs.ext4.tar"
        fi
        # boot artifacts
        mkdir -p "${dest}/boot"
        cp -a "${boot_dir}/." "${dest}/boot/"
        # composition.lock.json（同源核心）
        cp -a "${lock}" "${dest}/composition.lock.json"
        # SBOM + provenance
        cp -a "${sbom_path}" "${dest}/sbom.spdx.json"
        cp -a "${provenance_path}" "${dest}/provenance.json"
        # package_pins.json（溯源）
        cp -a "${pins}" "${dest}/package_pins.json"
    }

    # ── OTA 输入轨 ────────────────────────────────────────────────────────────
    agentos_log_info "prepare_outputs" "track=ota-input assemble"
    _sc_copy_common "${ota_dir}"

    # migrations/（供 RAUC bundle 的数据 schema 迁移）
    local migrations_src="${source_dir}/crates/agentos-update-core/migrations"
    mkdir -p "${ota_dir}/migrations"
    if [[ -d "${migrations_src}" ]]; then
        rsync -a --exclude '.git' "${migrations_src}/" "${ota_dir}/migrations/" 2>/dev/null || true
    else
        # migrations 目录占位（实际由迁移生成器产出）
        : >"${ota_dir}/migrations/.placeholder"
    fi

    # health-contract.json（OTA bundle 必含）
    local health_contract_src="${source_dir}/crates/agentos-update-core/health-contract.json"
    if [[ -f "${health_contract_src}" ]]; then
        cp -a "${health_contract_src}" "${ota_dir}/health-contract.json"
    else
        # 从 lock + profile 生成最小 health-contract.json（声明 health_gates）
        local profile_path
        profile_path="$(cd "$(dirname "${lock}")" && pwd)/../system-compose/profiles/${edition}.json"
        [[ -f "${profile_path}" ]] || profile_path=""
        local gates_json='[]'
        if [[ -n "${profile_path}" && -f "${profile_path}" ]]; then
            gates_json="$(jq -c '.health_gates // []' "${profile_path}")"
        fi
        jq -n --argjson gates "${gates_json}" \
            '{schema:"agentos.health_contract/v1", health_gates:$gates, base_security:{}}' \
            >"${ota_dir}/health-contract.json"
    fi

    # OTA 轨标记：no_ota_tar_reapply（OTA 轨本身是 RAUC A/B，不再走 tar reapply）
    printf '%s\n' '{"track":"ota-input","kind":"rauc-bundle-input","no_ota_tar_reapply":true}' \
        >"${ota_dir}/track.json"
    agentos_log_ok "prepare_outputs" "track=ota-input done path=${ota_dir}"

    # ── ISO 输入轨 ────────────────────────────────────────────────────────────
    agentos_log_info "prepare_outputs" "track=iso-input assemble"
    _sc_copy_common "${iso_dir}"

    # install-to-disk.sh：根据 edition 选择对应装盘器（from source-dir 真源）
    local install_script
    case "${edition}" in
        desktop) install_script="${source_dir}/deploy/desktop-image/install-to-disk.sh" ;;
        server)  install_script="${source_dir}/deploy/server-image/install-to-disk.sh" ;;
        *)
            agentos_log_error "prepare_outputs" "unknown edition for install-to-disk: ${edition}"
            return "${AGENTOS_EXIT_EDITION}"
            ;;
    esac
    if [[ -f "${install_script}" ]]; then
        install -m 755 "${install_script}" "${iso_dir}/install-to-disk.sh"
    else
        agentos_log_error "prepare_outputs" "install-to-disk.sh missing: ${install_script}"
        return "${AGENTOS_EXIT_UNKNOWN}"
    fi

    # ISO 轨标记：no_ota_tar_reapply=true（ISO 不得包含 OTA tar 解包步骤）
    printf '%s\n' \
        '{"track":"iso-input","kind":"iso-rootfs-input","no_ota_tar_reapply":true,"bake_policy":"no_ota_tar_reapply"}' \
        >"${iso_dir}/track.json"
    agentos_log_ok "prepare_outputs" "track=iso-input done path=${iso_dir}"

    # ── 同源校验：两轨 rootfs digest MUST 一致 ─────────────────────────────────
    agentos_log_info "prepare_outputs" "verify dual-track same-source rootfs"
    local ota_rootfs_digest="" iso_rootfs_digest=""
    if [[ -f "${ota_dir}/rootfs.ext4" ]]; then
        ota_rootfs_digest="sha256:$(agentos_sha256 "${ota_dir}/rootfs.ext4")"
    elif [[ -f "${ota_dir}/rootfs.ext4.tar" ]]; then
        ota_rootfs_digest="sha256:$(agentos_sha256 "${ota_dir}/rootfs.ext4.tar")"
    fi
    if [[ -f "${iso_dir}/rootfs.ext4" ]]; then
        iso_rootfs_digest="sha256:$(agentos_sha256 "${iso_dir}/rootfs.ext4")"
    elif [[ -f "${iso_dir}/rootfs.ext4.tar" ]]; then
        iso_rootfs_digest="sha256:$(agentos_sha256 "${iso_dir}/rootfs.ext4.tar")"
    fi

    if [[ -z "${ota_rootfs_digest}" || -z "${iso_rootfs_digest}" ]]; then
        agentos_log_error "prepare_outputs" \
            "missing rootfs digest in dual-track (ota=${ota_rootfs_digest} iso=${iso_rootfs_digest})"
        return "${AGENTOS_EXIT_SLOT_VERIFY}"
    fi
    if [[ "${ota_rootfs_digest}" != "${iso_rootfs_digest}" ]]; then
        agentos_log_error "prepare_outputs" \
            "dual-track rootfs digest mismatch ota=${ota_rootfs_digest} iso=${iso_rootfs_digest}"
        return "${AGENTOS_EXIT_SLOT_VERIFY}"
    fi
    if [[ -n "${source_rootfs_digest}" \
          && "${ota_rootfs_digest}" != "${source_rootfs_digest}" ]]; then
        agentos_log_error "prepare_outputs" \
            "ota rootfs digest != source rootfs digest (ota=${ota_rootfs_digest} source=${source_rootfs_digest})"
        return "${AGENTOS_EXIT_SLOT_VERIFY}"
    fi
    agentos_log_ok "prepare_outputs" \
        "dual-track same-source verified rootfs_digest=${ota_rootfs_digest}"

    # ── 校验 ISO 输出不含 OTA tar 解包步骤 ────────────────────────────────────
    # ISO install-to-disk.sh 不得引用 apply-ota-package-into-rootfs 或 build_runtime_ui_ota
    local iso_install="${iso_dir}/install-to-disk.sh"
    if [[ -f "${iso_install}" ]]; then
        if grep -qE 'apply-ota-package-into-rootfs|build_runtime_ui_ota|AGENTOS_OTA_PACKAGE' "${iso_install}"; then
            agentos_log_error "prepare_outputs" \
                "ISO install-to-disk.sh references OTA tar reapply (forbidden: no_ota_tar_reapply=true)"
            return "${AGENTOS_EXIT_ETC_DRIFT}"
        fi
    fi
    # ISO 轨不得包含 OTA tar 包
    if find "${iso_dir}" -name '*.tar.gz' -path '*ota*' 2>/dev/null | grep -q .; then
        agentos_log_error "prepare_outputs" \
            "ISO track contains OTA tar artifact (forbidden: no_ota_tar_reapply=true)"
        return "${AGENTOS_EXIT_ETC_DRIFT}"
    fi
    agentos_log_ok "prepare_outputs" "no_ota_tar_reapply=true verified on ISO track"

    return "${AGENTOS_EXIT_OK}"
}
