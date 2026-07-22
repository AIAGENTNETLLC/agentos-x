#!/usr/bin/env bash
# AgentOS X — 故障注入 21.16: 桌面 DM/CC/UI 冒烟失败
# SubTask 21.16: 模拟桌面 display manager / control center / UI 冒烟检查失败
#
# 六维期望（此场景）：
#   1. final_slot       = A
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_UI_HEALTH（802）/ HEALTH_GATE（800）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.16"
FAILURE_MODE="dm-crash"
DISPLAY_MANAGER="gdm"

usage() {
    cat >&2 <<USAGE
Usage: 21.16-desktop-dm-cc-ui-smoke-failure.sh [--display-manager <dm>] \\
  [--failure-mode dm-crash|cc-api-fail|ui-smoke-fail] [--work-dir <dir>] [--dry-run]

Optional (live test):
  --display-manager   DM name (gdm|lightdm|sddm, default: gdm)
  --failure-mode      dm-crash        → UI_HEALTH (802, DM segfault)
                      cc-api-fail     → UI_HEALTH (802, control center D-Bus API fail)
                      ui-smoke-fail   → UI_HEALTH (802, UI smoke test timeout)
  --work-dir          isolated work directory
  --dry-run           print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --display-manager) DISPLAY_MANAGER="$2"; shift 2;;
        --failure-mode)    FAILURE_MODE="$2"; shift 2;;
        --work-dir)        WORK="$2"; shift 2;;
        --dry-run)         DRY_RUN=1; shift;;
        -h|--help)         usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_16_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="A"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_UI_HEALTH"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_16() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: simulate ${FAILURE_MODE} on ${DISPLAY_MANAGER}, expect UI smoke fail → rollback"
        return 0
    fi

    case "${FAILURE_MODE}" in
        dm-crash)
            # 生成 drop-in 让 DM 启动后立即崩溃
            cat > "${WORK}/${DISPLAY_MANAGER}-crash.drop-in" <<DROPIN
[Service]
ExecStart=
ExecStart=/bin/sh -c 'sleep 2; kill -SEGV \$\$'
Restart=no
DROPIN
            agentos_log_ok "fi_21_16" \
                "DM ${DISPLAY_MANAGER} crash drop-in: ${WORK}/${DISPLAY_MANAGER}-crash.drop-in"
            ;;
        cc-api-fail)
            # 模拟 control center D-Bus API 返回错误
            cat > "${WORK}/cc-api-mock-fail.py" <<'PY'
#!/usr/bin/env python3
# 模拟 agentos-control-center D-Bus API 返回错误响应
import dbus.service, dbus.mainloop.glib
from gi.repository import GLib

class FakeCC(dbus.service.Object):
    def __init__(self, bus, path):
        dbus.service.Object.__init__(self, bus, path)

    @dbus.service.method("org.agentos.ControlCenter", in_signature="", out_signature="s")
    def GetHealth(self):
        raise dbus.exceptions.DBusException("agentos.fault_injection.cc_unhealthy",
                                            "UI health check failed (fault injected)")

dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
session_bus = dbus.SessionBus()
name = dbus.service.BusName("org.agentos.ControlCenter", session_bus)
obj = FakeCC(session_bus, "/org/agentos/ControlCenter")
loop = GLib.MainLoop()
loop.run()
PY
            chmod +x "${WORK}/cc-api-mock-fail.py"
            agentos_log_ok "fi_21_16" "CC API mock fail script: ${WORK}/cc-api-mock-fail.py"
            ;;
        ui-smoke-fail)
            # 生成 UI smoke 测试脚本（永远返回失败）
            cat > "${WORK}/ui-smoke-fail.sh" <<'SMOKE'
#!/usr/bin/env bash
# 模拟 UI 冒烟测试失败（找不到窗口管理器 / 无 X server）
set -euo pipefail
echo "[fi_21_16] UI smoke: no X server / no window manager detected"
exit 1
SMOKE
            chmod +x "${WORK}/ui-smoke-fail.sh"
            agentos_log_ok "fi_21_16" "UI smoke fail script: ${WORK}/ui-smoke-fail.sh"
            ;;
    esac

    agentos_log_info "fi_21_16" \
        "expected: boot-commit UI smoke gate fails → mark slot B bad → rollback to A"
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} mode=${FAILURE_MODE}"

inject_fault_21_16

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
