#!/usr/bin/env bash
# system-compose lib — 禁止 live 自动发现
#
# 契约：所有输入路径必须在 composition.lock.json 或 package_pins.json 中声明。
# 禁止扫描运行机 /opt /srv /var/cache 等目录做 live 兜底发现。
#
# 提供：
#   verify_input_declared <path> <lockfile> <pinsfile>
#   scan_for_live_fallback <lockfile> <pinsfile>
#
# 此文件由 compose-rootfs.sh source（亦可被直接执行）；自 sourcing agentos-common.sh。
# 退出码使用 AGENTOS_EXIT_*（AGENTOS_EXIT_ETC_DRIFT / AGENTOS_EXIT_UNKNOWN）。
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/../../lib/agentos-common.sh"

# 运行机 live 兜底目录黑名单：禁止任何输入引用这些路径。
# 这些是运行机/构建宿主的活态目录，不能作为受控装配输入。
SC_LIVE_DIR_PATTERN_REGEX='^/(opt|srv|var/cache|var/lib/apt|var/cache/apt|run|tmp|mnt|media)(/|$)'

# verify_input_declared <path> <lockfile> <pinsfile>
# 校验给定输入路径在 lock 或 pins 中被声明（以路径片段或 digest 形式出现）。
# 返回 0 = 已声明；非 0 = 未声明（live 兜底）。
verify_input_declared() {
    local path="$1"
    local lockfile="$2"
    local pinsfile="$3"

    if [[ -z "${path}" ]]; then
        agentos_log_error "verify_no_live" "empty input path"
        return 1
    fi

    # 1) 黑名单：任何输入路径直接落到运行机 live 目录 → 拒绝
    if [[ "${path}" =~ ${SC_LIVE_DIR_PATTERN_REGEX} ]]; then
        agentos_log_error "verify_no_live" \
            "input path references live host dir (forbidden): ${path}"
        return 1
    fi

    # 2) 已声明的根输入（lock/pins/profile/source-dir 本身）：放行。
    #    compose-rootfs.sh 入口传入的 lock / pins / profile / source-dir 是
    #    装配的受控根输入，其 digest 由 lock 中 package_pins_digest 与
    #    source_sha 锁定。
    local abs_lock abs_pins
    abs_lock="$(cd "$(dirname "${lockfile}")" && pwd)/$(basename "${lockfile}")" 2>/dev/null || abs_lock="${lockfile}"
    abs_pins="$(cd "$(dirname "${pinsfile}")" && pwd)/$(basename "${pinsfile}")" 2>/dev/null || abs_pins="${pinsfile}"
    local abs_path
    abs_path="$(cd "${path}" 2>/dev/null && pwd)" || abs_path="${path}"

    if [[ "${abs_path}" == "${abs_lock}" || "${abs_path}" == "${abs_pins}" ]]; then
        return 0
    fi

    # 3) source-dir：作为 lock 中 source_sha 锁定的根输入放行
    #    （调用方在 compose-rootfs.sh 中已校验 git HEAD == source_sha）
    if [[ -d "${abs_path}" && -d "${abs_path}/.git" ]]; then
        if command -v git >/dev/null 2>&1; then
            local head_sha
            head_sha="$(cd "${abs_path}" && git rev-parse HEAD 2>/dev/null || true)"
            local lock_source_sha
            lock_source_sha="$(agentos_composition_get "${lockfile}" '.source_sha' 2>/dev/null || true)"
            if [[ -n "${head_sha}" && -n "${lock_source_sha}" \
                  && "${head_sha}" == "${lock_source_sha}" ]]; then
                return 0
            fi
        fi
    fi

    # 4) profile JSON：edition profile 是装配器自身声明的受控文件，
    #    且其 edition 字段已与 lock edition 交叉校验。放行 profile 路径。
    local profile_dir
    profile_dir="$(cd "$(dirname "${abs_path}")" && pwd 2>/dev/null)" || profile_dir=""
    if [[ "${profile_dir}" == *"/system-compose/profiles" \
          && "${abs_path}" == *.json ]]; then
        local prof_edition
        prof_edition="$(jq -r '.edition // empty' "${abs_path}" 2>/dev/null || true)"
        local lock_edition
        lock_edition="$(agentos_composition_get "${lockfile}" '.edition' 2>/dev/null || true)"
        if [[ -n "${prof_edition}" && -n "${lock_edition}" \
              && "${prof_edition}" == "${lock_edition}" ]]; then
            return 0
        fi
    fi

    # 5) 在 lock/pins 内容中查找路径片段（受控声明匹配）
    #    将 path 转为可安全匹配的 basename 片段
    local fragment
    fragment="$(basename "${path}")"
    if [[ -n "${fragment}" && "${fragment}" != "." && "${fragment}" != "/" ]]; then
        # 转义正则元字符
        local esc_frag
        esc_frag="$(printf '%s' "${fragment}" | sed 's/[.[\*^$()+?{|]/\\&/g')"
        if grep -qE "${esc_frag}" "${lockfile}" 2>/dev/null \
            || grep -qE "${esc_frag}" "${pinsfile}" 2>/dev/null; then
            return 0
        fi
    fi

    agentos_log_error "verify_no_live" \
        "input not declared in lock/pins (live discovery forbidden): ${path}"
    return 1
}

# scan_for_live_fallback <lockfile> <pinsfile>
# 扫描 lock 与 pins 文件内容，若引用运行机 live 目录作为输入源则拒绝。
# 返回 0 = 干净；非 0 = 发现 live 兜底。
scan_for_live_fallback() {
    local lockfile="$1"
    local pinsfile="$2"
    local found_live=0
    local offending=""

    # 受控包源仅允许 forgejo_pool / r2_object（PackageSource 枚举），不得引用
    # 运行机本地路径。检查 source 字段不含 live 目录模式。
    local live_pattern='/\(opt\|srv\|var/cache\|var/lib/apt\|var/cache/apt\|run\|mnt\|media\)/'

    # 在 lock / pins 中搜 live 目录引用（路径形式，非 digest 字符串误命中）
    local hit
    hit="$(grep -nE "\"[^\"]*${live_pattern}[^\"]*\"" "${lockfile}" 2>/dev/null || true)"
    if [[ -n "${hit}" ]]; then
        found_live=1
        offending="${offending} ${lockfile}: ${hit}"
    fi
    hit="$(grep -nE "\"[^\"]*${live_pattern}[^\"]*\"" "${pinsfile}" 2>/dev/null || true)"
    if [[ -n "${hit}" ]]; then
        found_live=1
        offending="${offending} ${pinsfile}: ${hit}"
    fi

    # 检查 pins 的 source.type 仅为 forgejo_pool / r2_object
    local bad_types
    bad_types="$(jq -r '.packages[].source.type // empty' "${pinsfile}" 2>/dev/null \
        | grep -vE '^(forgejo_pool|r2_object)$' || true)"
    if [[ -n "${bad_types}" ]]; then
        found_live=1
        offending="${offending} pinsfile bad source.type: $(tr '\n' ' ' <<<"${bad_types}")"
    fi

    if [[ "${found_live}" -ne 0 ]]; then
        agentos_log_error "verify_no_live" \
            "live fallback / uncontrolled source detected in inputs:${offending}"
        return 1
    fi

    agentos_log_ok "verify_no_live" "no live discovery in lock/pins"
    return 0
}
