#!/usr/bin/env python3
"""Bridge legacy CC panel helpers → agentos-updated D-Bus (cloud.aiagentnet.UpdateManager).

e2fb9d4 / L1 control-center still spawns agentos-ota-{check,apply,status}.
ISO bake removed those helpers → panel shows「暂时无法更新」forever.
This bridge restores the helper names while talking to the real daemon.
"""
from __future__ import annotations

import json
import sys

DEST = "cloud.aiagentnet.UpdateManager"
PATH = "/cloud/aiagentnet/UpdateManager"
IFACE = "cloud.aiagentnet.UpdateManager"


def _bus_call(method: str, *args):
    try:
        import dbus  # type: ignore
    except ImportError:
        # fallback gdbus
        import re
        import subprocess

        # Build gdbus call — only empty-string arg methods used here.
        cmd = [
            "gdbus",
            "call",
            "--system",
            "--dest",
            DEST,
            "--object-path",
            PATH,
            "--method",
            f"{IFACE}.{method}",
        ]
        for a in args:
            cmd.append(str(a))
        out = subprocess.check_output(cmd, text=True, stderr=subprocess.STDOUT)
        # ('json...',) or ()
        m = re.search(r"\('((?:\\'|[^'])*)'", out)
        if m:
            s = m.group(1).encode("utf-8").decode("unicode_escape")
            return s
        if method in ("Download", "Install", "RequestReboot", "Cancel"):
            return None
        raise RuntimeError(f"gdbus parse failed: {out[:200]}")

    bus = dbus.SystemBus()
    obj = bus.get_object(DEST, PATH)
    iface = dbus.Interface(obj, IFACE)
    fn = getattr(iface, method)
    return fn(*args)


def cmd_check() -> int:
    try:
        raw = _bus_call("Check", "")
        info = json.loads(raw) if isinstance(raw, str) else raw
    except Exception as e:
        print(
            json.dumps(
                {
                    "ok": False,
                    "human_message": f"检查更新失败：{e}",
                    "phase": "failed",
                    "apply_state": "failed",
                    "update_available": False,
                    "percent": 0,
                },
                ensure_ascii=False,
            )
        )
        return 1
    ver = (info or {}).get("version") or ""
    size = int((info or {}).get("size_bytes") or 0)
    notes = (info or {}).get("release_notes") or ""
    available = bool(ver) and ver != "1.0.0-placeholder" and size > 0
    if available:
        human = f"发现可用更新 {ver}"
        phase = "update_available"
    else:
        human = notes if notes else "当前无可用更新"
        phase = "idle"
    # also print status-shaped object for panels that only read one shot
    print(
        json.dumps(
            {
                "ok": True,
                "version": ver,
                "size_bytes": size,
                "release_notes": notes,
                "human_message": human,
                "phase": phase,
                "apply_state": "idle",
                "update_available": available,
                "percent": 0,
                "visible": False,
            },
            ensure_ascii=False,
        )
    )
    return 0


def _map_status(st: dict) -> dict:
    phase = st.get("phase") or "idle"
    if isinstance(phase, dict):
        phase = "idle"
    # serde renames UpdateState to snake_case strings
    phase_s = str(phase)
    progress = st.get("progress")
    percent = 0
    if progress is not None:
        try:
            percent = int(float(progress) * 100)
        except (TypeError, ValueError):
            percent = 0
    done = st.get("bytes_done") or 0
    total = st.get("bytes_total") or 0
    if total and done is not None:
        try:
            percent = max(percent, int(100 * float(done) / float(total)))
        except (TypeError, ValueError, ZeroDivisionError):
            pass
    percent = max(0, min(100, percent))

    target = st.get("target_version") or ""
    current = st.get("current_version") or ""
    err = st.get("last_error_message") or ""

    in_flight = phase_s in (
        "checking",
        "downloading",
        "verifying",
        "preflight",
        "writing_inactive_slot",
        "verifying_inactive_slot",
        "health_checking",
        "committing",
    )
    update_available = phase_s == "update_available" or (
        bool(target) and phase_s in ("idle", "update_available", "ready_to_reboot")
    )

    if phase_s == "failed":
        apply_state = "failed"
        human = err or "更新未完成"
    elif phase_s in ("ready_to_reboot", "committed"):
        apply_state = "completed"
        human = f"更新完成（{target or current}）" if target or current else "更新完成"
        percent = 100
    elif in_flight:
        apply_state = "in_progress"
        human = {
            "checking": "正在检查更新…",
            "downloading": "正在下载更新…",
            "verifying": "正在校验…",
            "preflight": "正在准备安装…",
            "writing_inactive_slot": "正在安装更新…",
            "verifying_inactive_slot": "正在校验安装…",
            "health_checking": "正在健康检查…",
            "committing": "正在提交…",
        }.get(phase_s, "正在更新…")
    elif phase_s == "update_available":
        apply_state = "idle"
        human = f"发现可用更新 {target}" if target else "发现可用更新"
        update_available = True
    else:
        apply_state = "idle"
        if err and not target:
            human = err
        elif target and phase_s == "idle":
            human = f"发现可用更新 {target}"
            update_available = True
        else:
            human = "当前无可用更新" if not target else f"目标 {target}"

    # panel phase names for progress bar
    panel_phase = phase_s
    if phase_s == "writing_inactive_slot":
        panel_phase = "applying"
    if phase_s == "ready_to_reboot":
        panel_phase = "completed"

    return {
        "human_message": human,
        "message": human,
        "phase": panel_phase,
        "apply_state": apply_state,
        "percent": percent,
        "visible": in_flight,
        "update_available": bool(update_available),
        "current_version": current,
        "target_version": target,
        "last_error_message": err,
    }


def cmd_status() -> int:
    try:
        raw = _bus_call("GetStatus")
        st = json.loads(raw) if isinstance(raw, str) else raw
    except Exception as e:
        print(
            json.dumps(
                {
                    "human_message": f"无法读取更新状态：{e}",
                    "phase": "failed",
                    "apply_state": "failed",
                    "percent": 0,
                    "visible": False,
                    "update_available": False,
                },
                ensure_ascii=False,
            )
        )
        return 1
    print(json.dumps(_map_status(st or {}), ensure_ascii=False))
    return 0


def cmd_apply() -> int:
    # Product path: Download() on runtime CDN also applies tar (orchestrator).
    try:
        _bus_call("Download", "")
    except Exception as e:
        print(
            json.dumps(
                {
                    "ok": False,
                    "human_message": f"更新失败：{e}",
                    "phase": "failed",
                    "apply_state": "failed",
                    "percent": 0,
                    "update_available": True,
                },
                ensure_ascii=False,
            )
        )
        return 1
    # Print final status for panels that don't poll
    return cmd_status()


def main(argv: list[str]) -> int:
    name = argv[0].rsplit("/", 1)[-1]
    if name in ("agentos-ota-check", "check") or (len(argv) > 1 and argv[1] == "check"):
        return cmd_check()
    if name in ("agentos-ota-apply", "apply") or (len(argv) > 1 and argv[1] == "apply"):
        return cmd_apply()
    if name in ("agentos-ota-status", "status") or (len(argv) > 1 and argv[1] == "status"):
        return cmd_status()
    print("usage: agentos-ota-{check,apply,status}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
