#!/usr/bin/env bash
# AgentOS X — 故障注入六维断言共享库（shell 池脚本）
#
# Task 21: 所有 21.01-21.19 故障注入脚本 MUST source 此文件以获得
#   assert_six_dimensions() 函数。21.20 meta-test 通过 grep
#   'assert_six_dimensions' 验证 19 个场景脚本均调用此函数。
#
# 六维断言契约（与 spec.md 故障注入章节一致）：
#   1. final_slot         — A | B | recovery | unchanged
#   2. system_version     — /etc/os-release VERSION_ID（slot 内）
#   3. data_version       — /data/@agentos-state/version.json .data_version
#   4. ui_cli_status      — consistent | inconsistent（UI 与 CLI 状态一致）
#   5. error_code         — AGENTOS_EXIT_* 常量名（对齐 UpdateErrorCode u32）
#   6. recoverability     — auto-recover | manual-recover | unrecoverable
#
# 用法（在 21.0N 脚本中）：
#   source "$(dirname "$0")/lib-six-dimensions.sh"
#   assert_six_dimensions \
#       "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
#       "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"
#
# 契约：
#   - 依赖 agentos-common.sh（调用方须先 source）
#   - 依赖 DRY_RUN / WORK 全局变量（由调用方设置）
#   - 不硬编码路径/版本，均通过参数或运行时探测
set -euo pipefail

# ── 错误码常量名 → 数值映射（与 agentos-common.sh AGENTOS_EXIT_* 对齐）──
__six_dim_code_to_num() {
    local name="$1"
    case "${name}" in
        AGENTOS_EXIT_OK)                             echo 0;;
        AGENTOS_EXIT_UNKNOWN)                        echo 1;;
        AGENTOS_EXIT_CANCELLED)                      echo 2;;
        AGENTOS_EXIT_TIMEOUT)                        echo 3;;
        AGENTOS_EXIT_NETWORK)                        echo 100;;
        AGENTOS_EXIT_DOWNLOAD)                       echo 101;;
        AGENTOS_EXIT_CHECKSUM)                       echo 102;;
        AGENTOS_EXIT_CHANNEL_SIG)                    echo 200;;
        AGENTOS_EXIT_BUNDLE_SIG)                     echo 201;;
        AGENTOS_EXIT_DOWNGRADE)                      echo 202;;
        AGENTOS_EXIT_EDITION)                        echo 300;;
        AGENTOS_EXIT_ARCH)                           echo 301;;
        AGENTOS_EXIT_HARDWARE)                       echo 302;;
        AGENTOS_EXIT_BOOTLOADER)                     echo 303;;
        AGENTOS_EXIT_SCHEMA_RANGE)                   echo 304;;
        AGENTOS_EXIT_SPACE)                          echo 400;;
        AGENTOS_EXIT_POWER)                          echo 401;;
        AGENTOS_EXIT_DISK_HEALTH)                    echo 402;;
        AGENTOS_EXIT_SNAPSHOT_CAP)                   echo 403;;
        AGENTOS_EXIT_SERVICE_QUIESCE)                echo 404;;
        AGENTOS_EXIT_ETC_DRIFT)                      echo 405;;
        AGENTOS_EXIT_SLOT_WRITE)                     echo 500;;
        AGENTOS_EXIT_SLOT_VERIFY)                    echo 501;;
        AGENTOS_EXIT_BOOT_ENTRY)                     echo 502;;
        AGENTOS_EXIT_BOOT_VALIDATE)                  echo 600;;
        AGENTOS_EXIT_KERNEL_PANIC)                   echo 601;;
        AGENTOS_EXIT_INITRAMFS)                      echo 602;;
        AGENTOS_EXIT_SYSTEMD)                        echo 603;;
        AGENTOS_EXIT_MIGRATION)                      echo 700;;
        AGENTOS_EXIT_PG_CHECKPOINT)                  echo 701;;
        AGENTOS_EXIT_SCHEMA)                         echo 702;;
        AGENTOS_EXIT_SNAPSHOT)                       echo 703;;
        AGENTOS_EXIT_HEALTH_GATE)                    echo 800;;
        AGENTOS_EXIT_AGENTX_HEALTH)                  echo 801;;
        AGENTOS_EXIT_UI_HEALTH)                      echo 802;;
        AGENTOS_EXIT_SECURITY)                       echo 803;;
        AGENTOS_EXIT_ROLLBACK)                       echo 900;;
        AGENTOS_EXIT_BOTH_SLOTS)                     echo 901;;
        AGENTOS_EXIT_EDITION_TRANSITION_NOT_ALLOWED) echo 902;;
        *)                                           echo "${name}";;
    esac
}

# ── 运行时状态探测（live 模式）──────────────────────────────────────────────────
# 输出 6 行到 stdout：slot / sys_ver / data_ver / ui_cli / err_code / recoverability
__six_dim_query_actual() {
    local slot sys_ver data_ver ui_cli err_code recoverability

    # 1. final_slot：从 /proc/cmdline 读 agentos.slot=（live 系统才有）
    slot="$(awk -F'agentos.slot=' '{print $2}' /proc/cmdline 2>/dev/null | awk '{print $1}' || true)"
    [[ -z "${slot}" ]] && slot="unknown"

    # 2. system_version：/etc/os-release VERSION_ID
    sys_ver="$(. /etc/os-release 2>/dev/null && echo "${VERSION_ID:-unknown}" || echo unknown)"

    # 3. data_version：/data/@agentos-state/version.json .data_version
    if [[ -f /data/@agentos-state/version.json ]]; then
        data_ver="$(jq -r '.data_version // "unknown"' /data/@agentos-state/version.json 2>/dev/null || echo unknown)"
    else
        data_ver="unknown"
    fi

    # 4. ui_cli_status：agentx upgrade status --json 与 D-Bus GetState 比对
    local cli_state="unknown" ui_state="unknown"
    if command -v agentx >/dev/null 2>&1; then
        cli_state="$(agentx upgrade status --json 2>/dev/null | jq -r '.state // "unknown"' 2>/dev/null || echo unknown)"
    fi
    if command -v gdbus >/dev/null 2>&1; then
        ui_state="$(gdbus call --system --dest org.agentos.Updated \
            --object-path /org/agentos/Updated \
            --method org.agentos.Updated.GetState 2>/dev/null \
            | jq -r '.state // "unknown"' 2>/dev/null || echo unknown)"
    fi
    if [[ "${cli_state}" == "${ui_state}" ]]; then
        ui_cli="consistent"
    else
        ui_cli="inconsistent"
    fi

    # 5. error_code：agentx upgrade status --json .last_error_code（u32）
    if command -v agentx >/dev/null 2>&1; then
        err_code="$(agentx upgrade status --json 2>/dev/null | jq -r '.last_error_code // 0' 2>/dev/null || echo 0)"
    else
        err_code="0"
    fi

    # 6. recoverability：基于 rauc slot status 推断
    #    booted slot = rootfs → auto-recover（已恢复）
    #    booted slot = recovery → manual-recover
    #    无 booted slot → unrecoverable
    local booted_state="unknown"
    if command -v rauc >/dev/null 2>&1; then
        booted_state="$(rauc status --output-format=json 2>/dev/null \
            | jq -r '[.slots[] | select(.state=="booted") | .class] | .[0] // "unknown"' 2>/dev/null || echo unknown)"
    fi
    case "${booted_state}" in
        rootfs)         recoverability="auto-recover";;
        recovery)       recoverability="manual-recover";;
        unknown|"")     recoverability="unrecoverable";;
        *)              recoverability="auto-recover";;
    esac

    # 输出 6 行到 stdout（调用方用 read 逐行读取）
    printf '%s\n%s\n%s\n%s\n%s\n%s\n' \
        "${slot}" "${sys_ver}" "${data_ver}" "${ui_cli}" "${err_code}" "${recoverability}"
}

# ── 六维断言主函数 ─────────────────────────────────────────────────────────────
# 21.20 meta-test 通过 grep 'assert_six_dimensions' 验证存在性
#
# 参数（全部为期望值）：
#   $1 expected_final_slot        — A | B | recovery | unchanged
#   $2 expected_system_version    — 版本字符串或 "unchanged" 或 "*"
#   $3 expected_data_version      — 版本字符串或 "unchanged" 或 "*"
#   $4 expected_ui_cli_status     — consistent | inconsistent
#   $5 expected_error_code        — AGENTOS_EXIT_* 常量名（如 AGENTOS_EXIT_CHANNEL_SIG）
#   $6 expected_recoverability    — auto-recover | manual-recover | unrecoverable
#
# 返回：0 全部匹配 / 1 任一维度不匹配
assert_six_dimensions() {
    local exp_slot="$1"
    local exp_sys_version="$2"
    local exp_data_version="$3"
    local exp_ui_cli="$4"
    local exp_error_code="$5"
    local exp_recoverability="$6"

    # dry-run：仅打印期望值，不查询实际状态
    if [[ "${DRY_RUN:-0}" -eq 1 ]]; then
        echo "[dry-run] assert_six_dimensions:"
        echo "  1. final_slot       = ${exp_slot}"
        echo "  2. system_version   = ${exp_sys_version}"
        echo "  3. data_version     = ${exp_data_version}"
        echo "  4. ui_cli_status    = ${exp_ui_cli}"
        echo "  5. error_code       = ${exp_error_code}"
        echo "  6. recoverability   = ${exp_recoverability}"
        agentos_log_ok "six_dimensions_dry_run" \
            "slot=${exp_slot} sys=${exp_sys_version} data=${exp_data_version} ui_cli=${exp_ui_cli} err=${exp_error_code} recover=${exp_recoverability}"
        return 0
    fi

    # live 模式：查询实际六维状态
    local a_slot a_sys a_data a_ui_cli a_err a_recover
    {
        read -r a_slot
        read -r a_sys
        read -r a_data
        read -r a_ui_cli
        read -r a_err
        read -r a_recover
    } < <(__six_dim_query_actual)

    # 期望 error_code 常量名 → 数值
    local exp_err_num
    exp_err_num="$(__six_dim_code_to_num "${exp_error_code}")"

    # "unchanged" / "*" 作为通配符（不强制比对）
    local pass=0
    [[ "${exp_slot}"         == "unchanged" || "${exp_slot}"         == "*" || "${a_slot}"   == "${exp_slot}"         ]] || pass=1
    [[ "${exp_sys_version}"  == "unchanged" || "${exp_sys_version}"  == "*" || "${a_sys}"    == "${exp_sys_version}"  ]] || pass=1
    [[ "${exp_data_version}" == "unchanged" || "${exp_data_version}" == "*" || "${a_data}"   == "${exp_data_version}" ]] || pass=1
    [[ "${a_ui_cli}"         == "${exp_ui_cli}"         ]] || pass=1
    [[ "${a_err}"            == "${exp_err_num}"         ]] || pass=1
    [[ "${a_recover}"        == "${exp_recoverability}"  ]] || pass=1

    agentos_log_info "six_dimensions" \
        "slot=${a_slot}/${exp_slot} sys=${a_sys}/${exp_sys_version} data=${a_data}/${exp_data_version} ui_cli=${a_ui_cli}/${exp_ui_cli} err=${a_err}/${exp_err_num} recover=${a_recover}/${exp_recoverability}"

    if [[ "${pass}" -ne 0 ]]; then
        agentos_log_error "six_dimensions" "MISMATCH (pass=${pass})"
        return 1
    fi
    agentos_log_ok "six_dimensions" "all 6 dimensions match"
    return 0
}

# ── 故障注入通用辅助 ───────────────────────────────────────────────────────────
# 创建隔离工作目录（每个场景独立，避免相互污染）
six_dim_init_workdir() {
    local scenario_id="$1"
    local work_root="${WORK:-${TMPDIR:-/tmp}/agentos-fault-injection}"
    WORK="${work_root}/${scenario_id}-$$"
    mkdir -p "${WORK}"
    echo "${WORK}"
}

# 清理工作目录
six_dim_cleanup() {
    if [[ -n "${WORK:-}" && -d "${WORK}" ]]; then
        rm -rf "${WORK}" 2>/dev/null || true
    fi
}
