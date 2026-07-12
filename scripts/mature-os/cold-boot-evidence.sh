#!/usr/bin/env bash
# AgentOS X · 线 B · L0 冷启动 / 服务 / journal / health 占位取证
# 不冒充整机完成：仅收集证据，退出码 0=收集完成（检查项可有 FAIL 行）。
#
# 用法:
#   ./scripts/mature-os/cold-boot-evidence.sh [--out DIR] [--home AGENTX_HOME]
#   ssh user@host 'bash -s' < scripts/mature-os/cold-boot-evidence.sh -- --out /tmp/m1
set -u

OUT=""
AGENTX_HOME_OPT="${AGENTX_HOME:-}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      OUT="${2:-}"
      shift 2
      ;;
    --home)
      AGENTX_HOME_OPT="${2:-}"
      shift 2
      ;;
    -h|--help)
      sed -n '2,8p' "$0"
      exit 0
      ;;
    --)
      shift
      ;;
    *)
      echo "unknown arg: $1" >&2
      exit 2
      ;;
  esac
done

if [[ -z "$OUT" ]]; then
  OUT="${TMPDIR:-/tmp}/agentos-x-cold-boot-$$"
fi
mkdir -p "$OUT"
REPORT="$OUT/SUMMARY.txt"
: >"$REPORT"

log() {
  printf '%s\n' "$*" | tee -a "$REPORT"
}

run_capture() {
  local name="$1"
  shift
  local f="$OUT/${name}.txt"
  {
    echo "### CMD: $*"
    echo "### HOST: $(hostname 2>/dev/null || echo unknown)"
    echo "### UTC: $(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date)"
    echo
    "$@"
    local rc=$?
    echo
    echo "### RC=$rc"
  } >"$f" 2>&1 || true
  log "CAPTURE $name -> $f"
}

# 全程允许单项失败（本机 mac 无 systemctl 也要能出报告）
set +e

log "AgentOS X cold-boot evidence"
log "out=$OUT"
log "started_utc=$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date)"
log "---"

run_capture 01-uname uname -a
run_capture 02-os-release bash -c 'cat /etc/os-release 2>/dev/null | head -20'
run_capture 03-systemd-default systemctl get-default
run_capture 04-systemd-analyze bash -c 'systemd-analyze 2>/dev/null; echo; systemd-analyze blame 2>/dev/null | head -40'

UNITS=(
  agentx-pg-init.service
  agentx-firewall.service
  agentx-daemon.service
  agentx-api.service
  office-suite-api.service
  agentx-cosmic.service
  seatd.service
)

{
  echo "### unit is-enabled / is-active"
  for u in "${UNITS[@]}"; do
    en="$(systemctl is-enabled "$u" 2>&1)"
    ac="$(systemctl is-active "$u" 2>&1)"
    printf '%-32s enabled=%-16s active=%s\n' "$u" "$en" "$ac"
  done
  echo
  for u in "${UNITS[@]}"; do
    echo "===== status $u ====="
    systemctl --no-pager --full status "$u" 2>&1 | head -20
    echo
  done
} >"$OUT/05-systemctl-units.txt" 2>&1
log "CAPTURE 05-systemctl-units -> $OUT/05-systemctl-units.txt"

run_capture 06-journal-agentx \
  journalctl -b -u agentx-daemon -u agentx-api -u office-suite-api -u agentx-pg-init -u agentx-firewall -u agentx-cosmic --no-pager -n 200

{
  echo "### listen ports 18086 / 18200"
  if command -v ss >/dev/null 2>&1; then
    ss -lntp 2>/dev/null | grep -E '18086|18200' || echo "(no match)"
  elif command -v netstat >/dev/null 2>&1; then
    netstat -lntp 2>/dev/null | grep -E '18086|18200' || echo "(no match)"
  else
    echo "(ss/netstat missing)"
  fi
  echo
  echo "### curl agentx-api :18086"
  for path in /health / /api/v1/health; do
    code="$(curl -sS -m 5 -o "$OUT/curl-18086${path//\//_}.body" -w '%{http_code}' "http://127.0.0.1:18086${path}" 2>/dev/null)"
    echo "GET http://127.0.0.1:18086${path} -> http_code=${code:-ERR}"
  done
  echo
  echo "### curl office-suite-api :18200"
  for path in /health / /api/health; do
    code="$(curl -sS -m 5 -o "$OUT/curl-18200${path//\//_}.body" -w '%{http_code}' "http://127.0.0.1:18200${path}" 2>/dev/null)"
    echo "GET http://127.0.0.1:18200${path} -> http_code=${code:-ERR}"
  done
} >"$OUT/07-health-http.txt" 2>&1
log "CAPTURE 07-health-http -> $OUT/07-health-http.txt"

HOME_DIR="${AGENTX_HOME_OPT:-${AGENTX_HOME:-$HOME/.agentx}}"
{
  echo "### AGENTX_HOME candidate: $HOME_DIR"
  if command -v agentx >/dev/null 2>&1; then
    agentx --home "$HOME_DIR" version 2>&1
    echo
    agentx --home "$HOME_DIR" status 2>&1
    echo
    agentx --home "$HOME_DIR" doctor 2>&1
  else
    echo "agentx: not in PATH (SKIP CLI doctor)"
    command -v agentx || true
    ls -la /usr/local/bin/agentx /opt/agentx/bin/agentx 2>/dev/null || true
  fi
} >"$OUT/08-agentx-cli.txt" 2>&1
log "CAPTURE 08-agentx-cli -> $OUT/08-agentx-cli.txt"

{
  echo "### session / display (L1 placeholder)"
  echo "DISPLAY=${DISPLAY:-}"
  echo "WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-}"
  echo "XDG_SESSION_TYPE=${XDG_SESSION_TYPE:-}"
  loginctl list-sessions 2>&1 | head -20
  echo
  ps aux 2>/dev/null | grep -E '[c]osmic|[a]gentx' | head -40 || true
} >"$OUT/09-session-placeholder.txt" 2>&1
log "CAPTURE 09-session-placeholder -> $OUT/09-session-placeholder.txt"

log "---"
log "done_utc=$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date)"
log "NOTE: collection finished. Review files for PASS/FAIL; this script does not claim mature OS."
log "Map evidence to monorepo delivery/AGENTOS_X_MATURE_OS_ACCEPTANCE_TEMPLATE.md M1/M2."

echo
echo "Evidence written under: $OUT"
echo "Summary: $REPORT"
exit 0
