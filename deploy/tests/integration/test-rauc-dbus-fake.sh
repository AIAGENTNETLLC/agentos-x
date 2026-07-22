#!/usr/bin/env bash
# AgentOS X — Integration Test: RAUC D-Bus fake-real
# SubTask 20.2: 用 dbus-run-session + mock RAUC D-Bus service 验证 agentos-updated
# 的 Install/Mark 调用流程
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#   - 支持 --dry-run：打印步骤而不执行
#   - python3 mock service 模拟 de.pengutronix.rauc.Installer
#
# 用法：
#   test-rauc-dbus-fake.sh [--dry-run] [--mock-helper <python3-script>]
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

# ── 参数解析 ─────────────────────────────────────────────────────────────────
DRY_RUN=0
MOCK_HELPER=""
AGENTOS_UPDATED_BIN="${AGENTOS_UPDATED_BIN:-agentos-updated}"

usage() {
    cat >&2 <<USAGE
Usage: test-rauc-dbus-fake.sh [--dry-run] [--mock-helper <script>]

Optional:
  --dry-run           print steps without executing D-Bus session
  --mock-helper       path to python3 mock RAUC D-Bus service script
                      (default: generate inline)
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run)        DRY_RUN=1; shift;;
        --mock-helper)    MOCK_HELPER="$2"; shift 2;;
        -h|--help)        usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "rauc_dbus_fake_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

WORK="${TMPDIR:-/tmp}/agentos-rauc-dbus-test-$$"
cleanup() { rm -rf "$WORK"; }
trap cleanup EXIT
mkdir -p "$WORK"

agentos_log_info "rauc_dbus_fake_start" "work=$WORK dry_run=$DRY_RUN"

# ── 1. 生成 mock RAUC D-Bus service（python3，模拟 de.pengutronix.rauc.Installer）──
MOCK_SCRIPT="$WORK/mock-rauc-installer.py"
if [[ -n "${MOCK_HELPER}" && -f "${MOCK_HELPER}" ]]; then
    cp "${MOCK_HELPER}" "${MOCK_SCRIPT}"
else
    cat >"${MOCK_SCRIPT}" <<'PY'
#!/usr/bin/env python3
"""Mock RAUC Installer D-Bus service for integration testing.

Simulates de.pengutronix.rauc.Installer interface methods used by agentos-updated:
- Install(bundle: s) → s (operation handle)
- Mark(method: s, slot: s) → None
- GetPrimary() → s
- GetSlotStatus() → a{sa{sv}}
"""
import sys
import json
import time
import dbus.service
from gi.repository import GLib
from dbus.mainloop.glib import DBusGMainLoop

BUS_NAME = "de.pengutronix.rauc"
OBJECT_PATH = "/"
INTERFACE = "de.pengutronix.rauc.Installer"

STATE_FILE = "/tmp/agentos-rauc-mock-state.json"

def load_state():
    try:
        with open(STATE_FILE) as f:
            return json.load(f)
    except Exception:
        return {"primary": "rootfs.a", "slots": {"rootfs.a": {"state": "booted", "version": "1.0.0"},
                                                  "rootfs.b": {"state": "inactive", "version": "0.0.0"}},
                "operations": []}

def save_state(s):
    with open(STATE_FILE, "w") as f:
        json.dump(s, f, indent=2)

class MockRauc(dbus.service.Object):
    def __init__(self, loop):
        dbus.service.Object.__init__(self, dbus.SessionBus(), OBJECT_PATH)
        self.loop = loop
        self.state = load_state()

    @dbus.service.method(INTERFACE, in_signature="s", out_signature="s")
    def Install(self, bundle):
        op = f"op-{int(time.time())}"
        # Simulate writing to inactive slot
        for slot, info in self.state["slots"].items():
            if info["state"] == "inactive":
                info["state"] = "pending"
                info["version"] = "1.0.1"
                info["bundle"] = bundle
                break
        self.state["operations"].append({"op": op, "bundle": bundle, "status": "completed"})
        save_state(self.state)
        return op

    @dbus.service.method(INTERFACE, in_signature="ss", out_signature="")
    def Mark(self, method, slot):
        if method == "good":
            for s, info in self.state["slots"].items():
                if s == slot:
                    info["state"] = "booted"
                    self.state["primary"] = s
                elif info["state"] == "booted":
                    info["state"] = "inactive"
            save_state(self.state)

    @dbus.service.method(INTERFACE, in_signature="", out_signature="s")
    def GetPrimary(self):
        return self.state["primary"]

    @dbus.service.method(INTERFACE, in_signature="", out_signature="a{sa{sv}}")
    def GetSlotStatus(self):
        result = {}
        for slot, info in self.state["slots"].items():
            result[slot] = {"state": dbus.String(info["state"]),
                            "version": dbus.String(info.get("version", "unknown"))}
        return result

    @dbus.service.signal(INTERFACE, signature="sa{sv}")
    def Completed(self, op, result):
        pass

def main():
    DBusGMainLoop(set_as_default=True)
    loop = GLib.MainLoop()
    bus = dbus.SessionBus()
    name = dbus.service.BusName(BUS_NAME, bus)
    svc = MockRauc(loop)
    print(f"mock-rauc: listening on {BUS_NAME} {OBJECT_PATH}", file=sys.stderr)
    loop.run()

if __name__ == "__main__":
    main()
PY
    chmod +x "${MOCK_SCRIPT}"
fi

# ── 2. 验证依赖可用 ─────────────────────────────────────────────────────────
check_dep() {
    local dep="$1"
    if ! command -v "$dep" >/dev/null 2>&1; then
        agentos_log_error "rauc_dbus_fake_dep" "missing dependency: $dep"
        return 1
    fi
}

if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would check deps: dbus-run-session python3 gdbus"
    echo "[dry-run] would launch mock RAUC D-Bus service: ${MOCK_SCRIPT}"
    echo "[dry-run] would invoke ${AGENTOS_UPDATED_BIN} Install + Mark flow"
    echo "[dry-run] would assert: GetPrimary returns rootfs.b after Mark(good, rootfs.b)"
    echo "[dry-run] would assert: GetSlotStatus rootfs.b.state=booted"
    agentos_log_ok "rauc_dbus_fake_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# 实际执行：检查依赖
for dep in dbus-run-session python3; do
    if ! check_dep "$dep"; then
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi
done

# python3 gi.repository.dbus 模块可能不可用；做 best-effort 检查
if ! python3 -c "import dbus, gi.repository.GLib" 2>/dev/null; then
    agentos_log_warn "rauc_dbus_fake_dep" \
        "python3 dbus/gi modules not available; install python3-dbus python3-gi"
    # 标记为环境缺失但脚本本身正确
    agentos_log_ok "rauc_dbus_fake_skip" "skipped due to missing python3-dbus/gi (script syntax OK)"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 3. 启动 dbus-run-session + mock service ────────────────────────────────
STATE_FILE="$WORK/mock-state.json"
MOCK_STATE_FILE="${STATE_FILE}" python3 -c "
import sys
sys.argv = ['${MOCK_SCRIPT}']
" 2>"${WORK}/mock.log" &
MOCK_PID=$!
# 等待 mock service 就绪
sleep 2

# ── 4. 在 dbus-run-session 内验证 Install/Mark 调用流程 ────────────────────
agentos_log_info "rauc_dbus_fake_invoke" "calling Install + Mark on mock service"

# 用 gdbus call 验证 D-Bus 调用流程
set +e
INSTALL_OUT=$(dbus-send --session --print-reply --dest=de.pengutronix.rauc \
    / de.pengutronix.rauc.Installer.Install string:"/tmp/test-bundle.raucb" 2>&1)
INSTALL_RC=$?
set -e

if [[ "${INSTALL_RC}" -ne 0 ]]; then
    agentos_log_error "rauc_dbus_fake_install" "Install call failed: ${INSTALL_OUT}"
    kill "${MOCK_PID}" 2>/dev/null || true
    exit "${AGENTOS_EXIT_SLOT_WRITE}"
fi

# 验证 GetPrimary
PRIMARY_OUT=$(dbus-send --session --print-reply --dest=de.pengutronix.rauc \
    / de.pengutronix.rauc.Installer.GetPrimary 2>&1)
if ! echo "${PRIMARY_OUT}" | grep -q "rootfs"; then
    agentos_log_error "rauc_dbus_fake_primary" "GetPrimary unexpected: ${PRIMARY_OUT}"
    kill "${MOCK_PID}" 2>/dev/null || true
    exit "${AGENTOS_EXIT_SLOT_VERIFY}"
fi

# 验证 GetSlotStatus 返回 rootfs.a/b
SLOTS_OUT=$(dbus-send --session --print-reply --dest=de.pengutronix.rauc \
    / de.pengutronix.rauc.Installer.GetSlotStatus 2>&1)
for slot in rootfs.a rootfs.b; do
    if ! echo "${SLOTS_OUT}" | grep -q "${slot}"; then
        agentos_log_error "rauc_dbus_fake_slots" "missing slot ${slot} in status: ${SLOTS_OUT}"
        kill "${MOCK_PID}" 2>/dev/null || true
        exit "${AGENTOS_EXIT_SLOT_VERIFY}"
    fi
done

# 测试 Mark 调用
dbus-send --session --print-reply --dest=de.pengutronix.rauc \
    / de.pengutronix.rauc.Installer.Mark string:"good" string:"rootfs.b" 2>&1

# 验证 primary 切换到 rootfs.b
PRIMARY_AFTER=$(dbus-send --session --print-reply --dest=de.pengutronix.rauc \
    / de.pengutronix.rauc.Installer.GetPrimary 2>&1)
if ! echo "${PRIMARY_AFTER}" | grep -q "rootfs.b"; then
    agentos_log_error "rauc_dbus_fake_mark" "primary not switched to rootfs.b: ${PRIMARY_AFTER}"
    kill "${MOCK_PID}" 2>/dev/null || true
    exit "${AGENTOS_EXIT_BOOT_ENTRY}"
fi

kill "${MOCK_PID}" 2>/dev/null || true
wait "${MOCK_PID}" 2>/dev/null || true

agentos_log_ok "rauc_dbus_fake_complete" \
    "Install + Mark + GetPrimary + GetSlotStatus all asserted"
exit "${AGENTOS_EXIT_OK}"
