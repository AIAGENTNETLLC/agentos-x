#!/usr/bin/env bash
# AgentOS X · 线 B · L2 身份 / AGIN doctor 封装
# 仅封装 agentx status/doctor + 身份目录只读探针；不碰 agpk。
#
# 用法:
#   ./scripts/mature-os/identity-doctor.sh [--home AGENTX_HOME] [--out DIR]
#   AGENTX_HOME=/opt/agentx ./scripts/mature-os/identity-doctor.sh
set -u

HOME_DIR="${AGENTX_HOME:-$HOME/.agentx}"
OUT=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --home)
      HOME_DIR="${2:-}"
      shift 2
      ;;
    --out)
      OUT="${2:-}"
      shift 2
      ;;
    -h|--help)
      sed -n '2,8p' "$0"
      exit 0
      ;;
    *)
      echo "unknown arg: $1" >&2
      exit 2
      ;;
  esac
done

if [[ -z "$OUT" ]]; then
  OUT="${TMPDIR:-/tmp}/agentos-x-identity-doctor-$$"
fi
mkdir -p "$OUT"
REPORT="$OUT/identity-doctor.txt"
: >"$REPORT"

log() { printf '%s\n' "$*" | tee -a "$REPORT"; }

log "AgentOS X identity-doctor (L2 / M4 scaffold)"
log "utc=$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date)"
log "home=$HOME_DIR"
log "host=$(hostname 2>/dev/null || echo unknown)"
log "---"

set +e

if command -v agentx >/dev/null 2>&1; then
  log "### agentx version"
  agentx --home "$HOME_DIR" version 2>&1 | tee -a "$REPORT"
  log ""
  log "### agentx status"
  agentx --home "$HOME_DIR" status 2>&1 | tee -a "$REPORT"
  STATUS_RC=${PIPESTATUS[0]}
  log "status_rc=$STATUS_RC"
  log ""
  log "### agentx doctor"
  agentx --home "$HOME_DIR" doctor 2>&1 | tee -a "$REPORT"
  DOCTOR_RC=${PIPESTATUS[0]}
  log "doctor_rc=$DOCTOR_RC"
else
  log "WARN: agentx not in PATH"
  log "PATH=$PATH"
  for p in /usr/local/bin/agentx /opt/agentx/bin/agentx "$HOME_DIR/bin/agentx"; do
    if [[ -x "$p" ]]; then
      log "found binary: $p"
      "$p" --home "$HOME_DIR" status 2>&1 | tee -a "$REPORT"
      "$p" --home "$HOME_DIR" doctor 2>&1 | tee -a "$REPORT"
      break
    fi
  done
fi

log ""
log "### identity path probe (read-only; no secrets dump)"
if [[ -d "$HOME_DIR" ]]; then
  ls -la "$HOME_DIR" 2>&1 | tee -a "$REPORT"
  if [[ -d "$HOME_DIR/identity" ]]; then
    log "identity_dir=present"
    ls -la "$HOME_DIR/identity" 2>&1 | tee -a "$REPORT"
    # 仅尝试打印 agin 字段前缀，避免整文件密钥外泄
    if command -v python3 >/dev/null 2>&1; then
      python3 - "$HOME_DIR" <<'PY' 2>&1 | tee -a "$REPORT"
import json, os, sys
root = sys.argv[1]
candidates = []
for dirpath, _, files in os.walk(os.path.join(root, "identity")):
    for f in files:
        if f.endswith((".json", ".toml")):
            candidates.append(os.path.join(dirpath, f))
for path in candidates[:10]:
    try:
        with open(path, "r", encoding="utf-8") as fh:
            raw = fh.read(8192)
        if path.endswith(".json"):
            data = json.loads(raw)
            agin = data.get("agin") or data.get("AGIN") or ""
            status = data.get("status") or data.get("identity_status") or ""
            print(f"file={os.path.basename(path)} agin_prefix={str(agin)[:20]!r} status={status!r}")
        else:
            print(f"file={os.path.basename(path)} size={len(raw)} (non-json skipped detail)")
    except Exception as e:
        print(f"file={path} probe_error={type(e).__name__}")
if not candidates:
    print("no identity json/toml under identity/")
PY
    fi
  else
    log "identity_dir=missing under $HOME_DIR"
  fi
else
  log "home_dir=missing ($HOME_DIR)"
fi

log ""
log "### governance checklist (manual)"
log "- [ ] agent paths do not carry human JWT / Bearer tokens"
log "- [ ] human login may use ticket; agent uses HMAC/local AGIN material"
log "- [ ] doctor Identity field is OK before claiming M4 PASS"
log ""
log "NOTE: script exit 0 = report written. Map to ACCEPTANCE M4 only when Identity OK with evidence."
log "report=$REPORT"

echo
echo "Wrote: $REPORT"
echo "Dir:   $OUT"
exit 0
