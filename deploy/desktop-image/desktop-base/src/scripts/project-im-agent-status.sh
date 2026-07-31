#!/usr/bin/env bash
# Project IM Talk local-agent status JSON (no secrets). Customer-reproducible.
# Mirrors product-agentx::im_agent_status_projection so productize works even
# before a rebuilt agentx ships the Rust command.
set -euo pipefail

AGENTX_HOME="${AGENTX_HOME:-/opt/agentx}"
IDENTITY="${AGENTX_HOME}/identity/identity.json"
OUT="${AGENTX_HOME}/agent-status.json"
MIRROR="${HOME:-/home/agentx}/.config/agentnet/im-desktop/local-agent-status.json"

python3 - <<'PY' "$AGENTX_HOME" "$OUT" "$MIRROR"
import json, os, re, sys
from pathlib import Path

home = Path(sys.argv[1])
out = Path(sys.argv[2])
mirror = Path(sys.argv[3])

def load(p: Path):
    try:
        return json.loads(p.read_text(encoding="utf-8"))
    except Exception:
        return None

def looks_uuid(s: str) -> bool:
    return bool(re.fullmatch(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}", s or ""))

def norm_agent(pid: str) -> str:
    t = (pid or "").strip()
    if t.startswith("agent:"):
        return t
    if looks_uuid(t):
        return f"agent:{t}"
    return t

def principal_from_agin(agin: str):
    t = (agin or "").strip()
    if t.startswith("agin-"):
        rest = t[5:]
        if looks_uuid(rest):
            return f"agent:{rest}"
    return None

ident = load(home / "identity" / "identity.json") or {}
agin = (ident.get("agin") or "").strip() or None
bound = ident.get("binding") is not None

principal = None
for key in ("principal_id", "agent_principal_id"):
    if ident.get(key):
        principal = norm_agent(str(ident[key]))
        break

if not principal:
    for rel in (
        "runtime_credential.json",
        "credentials/runtime_credential.json",
        "config/runtime_credential.json",
    ):
        rc = load(home / rel) or {}
        aid = (rc.get("agent_id") or "").strip()
        if aid and not (":" in aid and not aid.startswith("agent:")):
            principal = norm_agent(aid)
            break

if not principal and agin:
    principal = principal_from_agin(agin)

if not principal:
    inst = (ident.get("instance_id") or "").strip()
    if inst.startswith("inst-") and looks_uuid(inst[5:]):
        principal = f"agent:{inst[5:]}"

principal = principal or ""

running = False
rs = load(home / "runtime_state.json") or {}
pid = None
if isinstance(rs.get("process_guard"), dict):
    pid = rs["process_guard"].get("pid")
pid = pid or rs.get("pid")
if pid:
    try:
        running = Path(f"/proc/{int(pid)}").exists()
    except Exception:
        running = False
if not running:
    try:
        p = (home / "agentx.pid").read_text().strip()
        running = Path(f"/proc/{int(p)}").exists()
    except Exception:
        pass

instance_id = (ident.get("instance_id") or "").strip() or None
status = {
    "principal_id": principal,
    "running": bool(running),
    "has_agin": bool(agin),
    "bound": bool(bound),
    "agin": agin,
    "instance_id": instance_id,
    "source": "project-im-agent-status.sh",
}
blob = json.dumps(status, ensure_ascii=False, indent=2) + "\n"
low = blob.lower()
for bad in ("hmac_secret", "api_secret", "private_key", "access_token", "refresh_token"):
    if bad in low:
        raise SystemExit(f"refusing secret-like field {bad}")

out.parent.mkdir(parents=True, exist_ok=True)
tmp = out.with_suffix(".json.tmp")
tmp.write_text(blob, encoding="utf-8")
tmp.chmod(0o644)
tmp.replace(out)

try:
    mirror.parent.mkdir(parents=True, exist_ok=True)
    mt = mirror.with_suffix(".json.tmp")
    mt.write_text(blob, encoding="utf-8")
    mt.chmod(0o644)
    mt.replace(mirror)
except Exception:
    pass

print(json.dumps({"path": str(out), **status, "ready_for_im_chat": bool(principal and bound and agin)}, ensure_ascii=False))
PY
