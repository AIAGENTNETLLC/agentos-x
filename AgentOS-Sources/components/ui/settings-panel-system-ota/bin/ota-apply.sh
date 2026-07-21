#!/bin/sh
# AgentOS UI · OTA apply 0.4.11
# Human UI: short Chinese phase + percent only.
# Technical detail → UI_LOG only.
#
# Elevation (product):
#   1) sudo -n SYS_PRIV nop  (probe) then sudo -n SYS_PRIV ota-apply
#      SYS_PRIV=/usr/local/lib/agentos-x/privileged-settings ONLY
#      FORBIDDEN probe: sudo -n true
#   2) pkexec SYS_PRIV ota-apply
#   3) zenity/kdialog password + sudo -S SYS_PRIV ota-apply
#
# Check/download runs as user (no elevation). Install needs root.
set -eu
_script=$0
while [ -L "$_script" ]; do
  _dir=$(CDPATH= cd -- "$(dirname "$_script")" && pwd)
  _link=$(readlink "$_script")
  case "$_link" in
    /*) _script=$_link ;;
    *) _script=$_dir/$_link ;;
  esac
done
HERE=$(CDPATH= cd -- "$(dirname "$_script")" && pwd)
# shellcheck source=/dev/null
. "$HERE/ota-i18n.sh"
# shellcheck source=/dev/null
. "$HERE/ota-progress-lib.sh"

API="${AGENTX_API_BASE:-http://127.0.0.1:18086}"
BASE="${AGENTOS_OTA_BASE_URL:-https://downloads.aiagentnet.cloud/ota}"
PRODUCT="${AGENTOS_OTA_PRODUCT:-agentx-runtime}"
CHANNEL="${AGENTOS_OTA_CHANNEL:-stable}"
INDEX_URL="${BASE}/${PRODUCT}/${CHANNEL}/latest.json"
export AGENTOS_OTA_PROGRESS="${AGENTOS_OTA_PROGRESS:-/tmp/agentos-ota-progress.json}"
PROGRESS="$AGENTOS_OTA_PROGRESS"
# Fixed system path only — never elevate a /tmp extract (breaks NOPASSWD path match).
SYS_PRIV="${AGENTOS_PRIVILEGED_SETTINGS:-/usr/local/lib/agentos-x/privileged-settings}"
PRIV="$SYS_PRIV"
AGENTX_HOME_PROD="${AGENTX_HOME:-/opt/agentx}"
UI_LOG="${AGENTOS_OTA_UI_LOG:-/tmp/agentos-ota-ui.log}"
SESS_DISPLAY="${DISPLAY:-}"
SESS_WAYLAND="${WAYLAND_DISPLAY:-}"
SESS_XAUTH="${XAUTHORITY:-}"
SESS_DBUS="${DBUS_SESSION_BUS_ADDRESS:-}"
SESS_XDG_RT="${XDG_RUNTIME_DIR:-}"
SESS_XDG_DESK="${XDG_CURRENT_DESKTOP:-}"
SESS_USER="${USER:-$(id -un 2>/dev/null || echo agentx)}"
export AGENTOS_OTA_PROGRESS_OWNER="$SESS_USER"
export PATH="/usr/local/bin:/usr/bin:/bin:${PATH:-}"

# WORKDIR must be user-writable. Root OTA leave /tmp/agentos-ota root:root 755 →
# curl -o latest.json fails with curl (23) and was mislabeled "无法检查更新".
_ota_pick_workdir() {
  _uid=$(id -u 2>/dev/null || echo 0)
  _cands=""
  if [ -n "${AGENTOS_OTA_WORKDIR:-}" ]; then
    _cands="$AGENTOS_OTA_WORKDIR"
  fi
  _cands="$_cands /tmp/agentos-ota-${_uid} /tmp/agentos-ota-${SESS_USER} ${TMPDIR:-/tmp}/agentos-ota-${_uid}"
  # only use shared /tmp/agentos-ota if already writable (never mkdir then fail write)
  if [ -d /tmp/agentos-ota ] && [ -w /tmp/agentos-ota ]; then
    _cands="$_cands /tmp/agentos-ota"
  fi
  for _d in $_cands; do
    [ -n "$_d" ] || continue
    mkdir -p "$_d" 2>/dev/null || continue
    if touch "$_d/.ota_write_test" 2>/dev/null; then
      rm -f "$_d/.ota_write_test" 2>/dev/null || true
      printf '%s\n' "$_d"
      return 0
    fi
  done
  # last resort: home
  _home="${HOME:-/tmp}/.agentos-ota"
  mkdir -p "$_home" 2>/dev/null || true
  printf '%s\n' "$_home"
}
WORKDIR=$(_ota_pick_workdir)
export AGENTOS_OTA_WORKDIR="$WORKDIR"

log_tech() {
  echo "$(date -Is 2>/dev/null || date) $*" >>"$UI_LOG" 2>/dev/null || true
}

ui_notify() {
  urgency="${1:-normal}"
  title="$2"
  body="$3"
  if command -v notify-send >/dev/null 2>&1; then
    env DISPLAY="$SESS_DISPLAY" WAYLAND_DISPLAY="$SESS_WAYLAND" \
      DBUS_SESSION_BUS_ADDRESS="$SESS_DBUS" XDG_RUNTIME_DIR="$SESS_XDG_RT" \
      notify-send -a AgentOS -u "$urgency" -i software-update-available \
      "$title" "$body" 2>/dev/null || true
  fi
  log_tech "NOTIFY[$urgency] $title — $body"
}

ota_progress() {
  phase="$1"
  human="$2"
  pct="${3:-0}"
  ok="${4:-}"
  err="${5:-}"
  ota_progress_write "$phase" "$human" "$pct" "$ok" "$err" || true
  log_tech "[$phase] ${6:-$human}"
}

# --- elevation probes (path-limited NOPASSWD) ---

sudo_bin_ok() {
  command -v sudo >/dev/null 2>&1 || return 1
  _own=$(stat -c %U /usr/bin/sudo 2>/dev/null || echo "")
  [ "$_own" = root ] || return 1
  return 0
}

# Probe the REAL NOPASSWD target — never "sudo -n true".
sudo_nopasswd_priv() {
  sudo_bin_ok || return 1
  [ -x "$SYS_PRIV" ] || return 1
  # nop verb added 0.4.10; older priv may print usage — still counts as elevated if no password error
  _err=$(sudo -n "$SYS_PRIV" nop 2>&1) || _rc=$?
  _rc=${_rc:-0}
  echo "$_err" | grep -qi 'password is required' && return 1
  echo "$_err" | grep -qi 'a terminal is required' && return 1
  echo "$_err" | grep -qi 'no tty' && return 1
  # success: nop returns ok json, or old binary returns usage after elevating
  if echo "$_err" | grep -q '"ok"[[:space:]]*:[[:space:]]*true'; then
    return 0
  fi
  if [ "$_rc" -eq 0 ]; then
    return 0
  fi
  # elevated but unknown verb → usage exit 2 without password prompt
  if echo "$_err" | grep -qi 'usage:\|privileged-settings'; then
    return 0
  fi
  # try without nop (empty → usage) only if nop missing entirely
  _err2=$(sudo -n "$SYS_PRIV" 2>&1) || true
  echo "$_err2" | grep -qi 'password is required' && return 1
  echo "$_err2" | grep -qi 'usage:\|privileged-settings' && return 0
  return 1
}

pkexec_usable() {
  command -v pkexec >/dev/null 2>&1 || return 1
  _own=$(stat -c %U /usr/bin/pkexec 2>/dev/null || echo "")
  [ "$_own" = root ] || return 1
  _mode=$(stat -c %a /usr/bin/pkexec 2>/dev/null || echo 0)
  case "$_mode" in
    4*|2*|6*|7*) return 0 ;;
    *) return 1 ;;
  esac
}

pkexec_env() {
  pkexec env \
    DISPLAY="$SESS_DISPLAY" \
    WAYLAND_DISPLAY="$SESS_WAYLAND" \
    XAUTHORITY="$SESS_XAUTH" \
    DBUS_SESSION_BUS_ADDRESS="$SESS_DBUS" \
    XDG_RUNTIME_DIR="$SESS_XDG_RT" \
    XDG_CURRENT_DESKTOP="$SESS_XDG_DESK" \
    AGENTOS_OTA_PROGRESS="$PROGRESS" \
    AGENTOS_OTA_PROGRESS_OWNER="$SESS_USER" \
    AGENTOS_OTA_WORKDIR="$WORKDIR" \
    AGENTOS_OTA_PRIV_STAGE="${AGENTOS_OTA_PRIV_STAGE:-}" \
    AGENTX_HOME="$AGENTX_HOME_PROD" \
    PATH="/usr/local/bin:/usr/bin:/bin" \
    "$@"
}

sudo_with_password_dialog() {
  sudo_bin_ok || return 1
  [ -x "$SYS_PRIV" ] || return 1

  pass=""
  if command -v zenity >/dev/null 2>&1; then
    pass=$(
      env DISPLAY="$SESS_DISPLAY" WAYLAND_DISPLAY="$SESS_WAYLAND" \
        DBUS_SESSION_BUS_ADDRESS="$SESS_DBUS" XDG_RUNTIME_DIR="$SESS_XDG_RT" \
        zenity --password --title="系统更新" \
        --text="需要管理员密码以继续系统更新" 2>/dev/null || true
    )
  elif command -v kdialog >/dev/null 2>&1; then
    pass=$(
      env DISPLAY="$SESS_DISPLAY" WAYLAND_DISPLAY="$SESS_WAYLAND" \
        kdialog --password "需要管理员密码以继续系统更新" 2>/dev/null || true
    )
  else
    return 1
  fi
  [ -n "$pass" ] || return 1

  # Flags only — never "sudo env" (breaks path-limited NOPASSWD)
  if [ -n "${AGENTOS_OTA_PRIV_STAGE:-}" ] && [ -f "$AGENTOS_OTA_PRIV_STAGE" ]; then
    printf '%s\n' "$pass" | sudo -S -p '' "$SYS_PRIV" ota-apply \
      --progress-file "$PROGRESS" \
      --progress-owner "$SESS_USER" \
      --workdir "$WORKDIR" \
      --priv-stage "$AGENTOS_OTA_PRIV_STAGE" \
      "$@"
  else
    printf '%s\n' "$pass" | sudo -S -p '' "$SYS_PRIV" ota-apply \
      --progress-file "$PROGRESS" \
      --progress-owner "$SESS_USER" \
      --workdir "$WORKDIR" \
      "$@"
  fi
}

# If package ships newer privileged-settings, stage it for root to install first.
# Elevation always targets SYS_PRIV (system path), never /tmp extract.
ensure_sys_priv_from_pkg() {
  _pkg="$1"
  [ -f "$_pkg" ] || return 0
  BOOT="$WORKDIR/priv-from-pkg"
  rm -rf "$BOOT"
  mkdir -p "$BOOT"
  if tar -xzf "$_pkg" -C "$BOOT" ./system-ui/lib/privileged-settings 2>/dev/null \
    && [ -f "$BOOT/system-ui/lib/privileged-settings" ]; then
    chmod 755 "$BOOT/system-ui/lib/privileged-settings"
    export AGENTOS_OTA_PRIV_STAGE="$BOOT/system-ui/lib/privileged-settings"
    log_tech "staged package privileged-settings for root install"
  fi
}

run_elevated_ota() {
  # T6: never concatenate flags into one word-split string
  # 1) path-limited NOPASSWD happy path
  if [ -x "$SYS_PRIV" ] && sudo_nopasswd_priv; then
    ota_progress elevating "正在安装更新…" 55 "" "" "elev:sudo-n-priv"
    ui_notify normal "系统更新" "正在安装更新…"
    if [ -n "${AGENTOS_OTA_PRIV_STAGE:-}" ] && [ -f "$AGENTOS_OTA_PRIV_STAGE" ]; then
      sudo -n "$SYS_PRIV" ota-apply \
        --progress-file "$PROGRESS" \
        --progress-owner "$SESS_USER" \
        --workdir "$WORKDIR" \
        --priv-stage "$AGENTOS_OTA_PRIV_STAGE" \
        "$@"
    else
      sudo -n "$SYS_PRIV" ota-apply \
        --progress-file "$PROGRESS" \
        --progress-owner "$SESS_USER" \
        --workdir "$WORKDIR" \
        "$@"
    fi
    return $?
  fi

  # 2) pkexec
  if [ -x "$SYS_PRIV" ] && pkexec_usable; then
    ota_progress elevating "请输入管理员密码以继续…" 52 "" "" "elev:pkexec"
    ui_notify normal "系统更新" "请在弹窗中确认管理员权限"
    ota_msg need_admin >&2 || true
    if [ -n "${AGENTOS_OTA_PRIV_STAGE:-}" ] && [ -f "$AGENTOS_OTA_PRIV_STAGE" ]; then
      pkexec "$SYS_PRIV" ota-apply \
        --progress-file "$PROGRESS" \
        --progress-owner "$SESS_USER" \
        --workdir "$WORKDIR" \
        --priv-stage "$AGENTOS_OTA_PRIV_STAGE" \
        "$@"
    else
      pkexec "$SYS_PRIV" ota-apply \
        --progress-file "$PROGRESS" \
        --progress-owner "$SESS_USER" \
        --workdir "$WORKDIR" \
        "$@"
    fi
    return $?
  fi

  # 3) password dialog + sudo -S
  if [ -x "$SYS_PRIV" ]; then
    ota_progress elevating "请输入管理员密码以继续…" 52 "" "" "elev:password-dialog"
    ui_notify normal "系统更新" "请输入管理员密码"
    if sudo_with_password_dialog "$@"; then
      return 0
    fi
    log_tech "elev:password-dialog failed or cancelled"
  fi

  if [ "$(id -u)" -eq 0 ]; then
    ota_progress elevating "正在安装更新…" 55 "" "" "elev:root"
    if [ -n "${AGENTOS_OTA_PRIV_STAGE:-}" ] && [ -f "$AGENTOS_OTA_PRIV_STAGE" ]; then
      env AGENTX_HOME="$AGENTX_HOME_PROD" "$SYS_PRIV" ota-apply \
        --progress-file "$PROGRESS" --progress-owner "$SESS_USER" --workdir "$WORKDIR" \
        --priv-stage "$AGENTOS_OTA_PRIV_STAGE" "$@" 2>/dev/null \
        || env AGENTX_HOME="$AGENTX_HOME_PROD" agentx upgrade "$@"
    else
      env AGENTX_HOME="$AGENTX_HOME_PROD" "$SYS_PRIV" ota-apply \
        --progress-file "$PROGRESS" --progress-owner "$SESS_USER" --workdir "$WORKDIR" \
        "$@" 2>/dev/null \
        || env AGENTX_HOME="$AGENTX_HOME_PROD" agentx upgrade "$@"
    fi
    return $?
  fi

  log_tech "elev:fail sudo_owner=$(stat -c %U:%a /usr/bin/sudo 2>/dev/null) pkexec_owner=$(stat -c %U:%a /usr/bin/pkexec 2>/dev/null) sys_priv=$SYS_PRIV"
  return 127
}

# --- main: check+download as user (no elevation); install elevated ---

ota_progress_make_writable "$PROGRESS"
: >"$UI_LOG" 2>/dev/null || true
chmod a+rw "$UI_LOG" 2>/dev/null || true

ota_progress starting "正在准备更新…" 5 "" "" "start"
ui_notify normal "系统更新" "正在准备更新…"

# CHECK (user, no sudo) — CDN first so API-down never means "detect nothing"
ota_progress checking "正在检查更新…" 12 "" "" "check-cdn"
mkdir -p "$WORKDIR" 2>/dev/null || true
log_tech "workdir=$WORKDIR writable_test=$(touch "$WORKDIR/.w" 2>/dev/null && rm -f "$WORKDIR/.w" && echo yes || echo no)"

check_ok=0
check_err=""
if ! touch "$WORKDIR/.w" 2>/dev/null; then
  check_err="workdir_not_writable:$WORKDIR"
  log_tech "ERR $check_err"
else
  rm -f "$WORKDIR/.w" 2>/dev/null || true
  if curl -fsSL --max-time 30 -o "$WORKDIR/latest.json" "$INDEX_URL" 2>>"$UI_LOG"; then
    check_ok=1
    log_tech "check: CDN ok $INDEX_URL"
  else
    _curl_rc=$?
    log_tech "check: CDN fail rc=$_curl_rc url=$INDEX_URL"
    # API fallback
    if curl -fsSL --max-time 20 -o "$WORKDIR/api-check.json" \
      "${API}/api/v1/ax/ota/check" 2>>"$UI_LOG"; then
      if python3 - "$WORKDIR/api-check.json" "$WORKDIR/latest.json" <<'PY' 2>>"$UI_LOG"
import json,sys
d=json.load(open(sys.argv[1]))
out={}
out["version"]=d.get("latest_version") or d.get("version") or (d.get("release") or {}).get("version")
out["build"]=d.get("build") or (d.get("release") or {}).get("build")
out["download_url"]=d.get("download_url") or (d.get("release") or {}).get("download_url")
out["artifact_sha256"]=d.get("artifact_sha256") or (d.get("release") or {}).get("artifact_sha256")
out["artifact_size"]=d.get("artifact_size") or (d.get("release") or {}).get("artifact_size")
out["signature"]=d.get("signature") or (d.get("release") or {}).get("signature")
out["product"]=d.get("product") or "agentx-runtime"
out["channel"]=d.get("channel") or "stable"
if not out.get("version") or not out.get("download_url"):
    raise SystemExit(1)
json.dump(out, open(sys.argv[2],"w"))
print(out["version"])
PY
      then
        check_ok=1
        log_tech "check: API ok"
      fi
    fi
    if [ "$check_ok" -ne 1 ]; then
      check_err="fetch_index_failed:cdn_rc=${_curl_rc:-?}+api"
    fi
  fi
fi

if [ "$check_ok" -ne 1 ]; then
  # Do not blame "source" when local write failed (curl 23 / root-owned workdir)
  case "$check_err" in
    workdir_not_writable*)
      ota_progress failed "更新缓存目录不可写" 0 false "workdir_not_writable" "$check_err"
      ui_notify critical "系统更新" "更新缓存目录不可写，请重试"
      echo "{\"ok\":false,\"error\":\"workdir_not_writable\",\"workdir\":\"$WORKDIR\",\"human_message\":\"更新缓存目录不可写\"}"
      ;;
    *)
      ota_progress failed "暂时无法检查更新" 0 false "source_missing" "${check_err:-fetch index failed}"
      ui_notify critical "系统更新" "暂时无法检查更新"
      echo "{\"ok\":false,\"error\":\"source_missing\",\"workdir\":\"$WORKDIR\",\"detail\":\"$check_err\",\"human_message\":\"暂时无法检查更新\"}"
      ;;
  esac
  exit 5
fi

V=$(python3 -c 'import json;print(json.load(open("'"$WORKDIR"'/latest.json"))["version"])')
URL=$(python3 -c 'import json;print(json.load(open("'"$WORKDIR"'/latest.json"))["download_url"])')
# T4: local version stamps
LOCAL_V=""
for _vf in /opt/agentx/version /etc/agentx/version "${AGENTX_HOME_PROD}/version"; do
  if [ -f "$_vf" ]; then
    LOCAL_V=$(tr -d " \n\r\t" <"$_vf" 2>/dev/null || true)
    [ -n "$LOCAL_V" ] && break
  fi
done
ota_progress checking "发现版本 ${V}" 20 "" "" "found $V local=${LOCAL_V:-?}"
ui_notify normal "系统更新" "发现版本 ${V}"
log_tech "check: version=$V local=$LOCAL_V url=$URL"
if [ -n "$LOCAL_V" ] && [ "$LOCAL_V" = "$V" ]; then
  ota_progress completed "已是最新（${V}）" 100 true "" "already-latest $V"
  ui_notify normal "系统更新" "已是最新 ${V}"
  echo "{\"ok\":true,\"version\":\"$V\",\"already_latest\":true,\"human_message\":\"已是最新\"}"
  ota_msg apply_ok >&2 || true
  exit 0
fi

PKG="$WORKDIR/agentx-${V}.tar.gz"
ota_progress downloading "正在下载更新…" 35 "" "" "fetch $V"
ui_notify normal "系统更新" "正在下载更新…"
if ! curl -fsSL --max-time 900 -o "$PKG" "$URL" 2>>"$UI_LOG"; then
  ota_progress failed "下载失败" 0 false "download_failed" "download failed"
  ui_notify critical "系统更新" "下载失败"
  exit 4
fi

ensure_sys_priv_from_pkg "$PKG"

ota_progress applying "正在安装更新…" 60 "" "" "apply $V"
set +e
run_elevated_ota --to-version "$V" --package "$PKG" --ota-manifest "$WORKDIR/latest.json"
rc=$?
set -e

ota_progress_make_writable "$PROGRESS"

if [ "$rc" -eq 127 ]; then
  ota_progress failed "需要管理员权限" 0 false "privilege_required" "no elevation path"
  ui_notify critical "系统更新" "需要管理员权限。请确认后重试。"
  echo "{\"ok\":false,\"error\":\"privilege_required\",\"human_message\":\"需要管理员权限\"}"
  exit 3
fi
if [ "$rc" -ne 0 ]; then
  ota_progress failed "更新未完成" 0 false "upgrade_failed" "exit $rc"
  ui_notify critical "系统更新" "更新未完成，请稍后重试。"
  echo "{\"ok\":false,\"error\":\"upgrade_failed\",\"exit\":$rc,\"human_message\":\"更新未完成\"}"
  exit "$rc"
fi

ota_progress completed "更新完成" 100 true "" "completed $V"
ui_notify normal "系统更新" "更新完成"
echo "{\"ok\":true,\"version\":\"$V\",\"human_message\":\"更新完成\",\"progress_file\":\"$PROGRESS\"}"
ota_msg apply_ok >&2 || true
exit 0
