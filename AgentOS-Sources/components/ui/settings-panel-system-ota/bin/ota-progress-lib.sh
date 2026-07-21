#!/bin/sh
# Shared progress-file hygiene for AgentOS OTA UI helpers.
# Progress JSON = human UI surface. Technical detail → AGENTOS_OTA_UI_LOG only.
#
# Iron rules (kent 2026-07-19 fix):
# - NEVER require "sudo -n true" to write progress (path-limited NOPASSWD only).
# - If primary /tmp/agentos-ota-progress.json is root-sticky, write user fallbacks.
# - status reads primary + fallbacks by mtime.
#
# shellcheck shell=sh

ota_progress_default_path() {
  printf '%s\n' "${AGENTOS_OTA_PROGRESS:-/tmp/agentos-ota-progress.json}"
}

ota_progress_uid_path() {
  _u="${AGENTOS_OTA_PROGRESS_OWNER:-${SUDO_USER:-${USER:-$(id -un 2>/dev/null || echo user)}}}"
  _id=$(id -u "$_u" 2>/dev/null || id -u 2>/dev/null || echo 0)
  printf '%s\n' "/tmp/agentos-ota-progress.${_id}.json"
}

ota_progress_user_path() {
  printf '%s\n' "/tmp/agentos-ota-progress.user"
}

# Best-effort make path writable without "sudo -n true".
ota_progress_make_writable() {
  _p="${1:-$(ota_progress_default_path)}"
  _owner="${AGENTOS_OTA_PROGRESS_OWNER:-${SUDO_USER:-${USER:-}}}"
  _dir=$(dirname "$_p")
  mkdir -p "$_dir" 2>/dev/null || true

  if [ -e "$_p" ] && [ ! -w "$_p" ]; then
    if [ "$(id -u)" -eq 0 ]; then
      rm -f "$_p" 2>/dev/null || true
    else
      # Prefer path-limited privileged-settings over sudo -n true
      _priv="${AGENTOS_PRIVILEGED_SETTINGS:-/usr/local/lib/agentos-x/privileged-settings}"
      if [ -x /usr/bin/sudo ] && [ -x "$_priv" ]; then
        # Only if sudo itself is root-owned (setuid intact)
        _sown=$(stat -c %U /usr/bin/sudo 2>/dev/null || echo "")
        if [ "$_sown" = root ]; then
          # Try fix via root nop then direct rm — nop proves elevation; still need rm.
          # Use sudo -n on a shell one-liner is NOT in sudoers — so only rm via install path.
          # Fall through to alternate paths if primary stuck.
          :
        fi
      fi
    fi
  fi

  if [ ! -e "$_p" ]; then
    : >"$_p" 2>/dev/null || true
  fi

  if [ "$(id -u)" -eq 0 ]; then
    chmod 666 "$_p" 2>/dev/null || chmod a+rw "$_p" 2>/dev/null || true
    if [ -n "$_owner" ] && id "$_owner" >/dev/null 2>&1; then
      chown "$_owner:" "$_p" 2>/dev/null || true
      chmod 664 "$_p" 2>/dev/null || chmod 666 "$_p" 2>/dev/null || true
    fi
  else
    chmod u+rw "$_p" 2>/dev/null || true
    chmod a+r "$_p" 2>/dev/null || true
  fi
}

# Write JSON to one path (returns 0 on success).
_ota_progress_write_one() {
  _dest="$1"
  _body="$2"
  _dir=$(dirname "$_dest")
  mkdir -p "$_dir" 2>/dev/null || true
  _tmp="${_dest}.tmp.$$"
  printf '%s\n' "$_body" >"$_tmp" 2>/dev/null || return 1
  if mv -f "$_tmp" "$_dest" 2>/dev/null; then
    chmod a+r "$_dest" 2>/dev/null || true
    return 0
  fi
  if cat "$_tmp" >"$_dest" 2>/dev/null; then
    rm -f "$_tmp" 2>/dev/null || true
    chmod a+r "$_dest" 2>/dev/null || true
    return 0
  fi
  rm -f "$_tmp" 2>/dev/null || true
  return 1
}

# args: phase human_msg percent [ok_bool] [error_code]
ota_progress_write() {
  _phase="$1"
  _msg="$2"
  _pct="${3:-0}"
  _ok="${4:-}"
  _err="${5:-}"
  _p="${AGENTOS_OTA_PROGRESS:-/tmp/agentos-ota-progress.json}"
  ota_progress_make_writable "$_p"
  _ts=$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date)
  _msg_esc=$(printf '%s' "$_msg" | tr '\n\r' '  ' | sed 's/"/\\"/g')
  _state="in_progress"
  case "$_phase" in
    idle|ready) _state="idle" ;;
    completed) _state="completed" ;;
    failed|blocked) _state="$_phase" ;;
  esac
  _body=$(
    printf '{"phase":"%s","message":"%s","human_message":"%s","percent":%s,"apply_state":"%s","updated_at":"%s"' \
      "$_phase" "$_msg_esc" "$_msg_esc" "$_pct" "$_state" "$_ts"
    if [ -n "$_ok" ]; then
      printf ',"ok":%s' "$_ok"
    fi
    if [ -n "$_err" ]; then
      _err_esc=$(printf '%s' "$_err" | tr '\n\r' '  ' | sed 's/"/\\"/g')
      printf ',"error":"%s"' "$_err_esc"
    fi
    printf '}'
  )

  _ok_write=0
  if _ota_progress_write_one "$_p" "$_body"; then
    _ok_write=1
  fi
  # Always also write user-owned fallbacks so status/UI can see progress even if
  # primary path is root-sticky from a previous elevated run.
  _uidp=$(ota_progress_uid_path)
  _userp=$(ota_progress_user_path)
  _ota_progress_write_one "$_uidp" "$_body" || true
  _ota_progress_write_one "$_userp" "$_body" || true

  if [ "$_ok_write" -eq 1 ]; then
    ota_progress_make_writable "$_p"
    return 0
  fi
  # Primary failed but fallback may have succeeded
  if [ -f "$_uidp" ] || [ -f "$_userp" ]; then
    return 0
  fi
  return 1
}

# Emit best progress JSON path for status (freshest readable).
ota_progress_resolve_readable() {
  _primary="${AGENTOS_OTA_PROGRESS:-/tmp/agentos-ota-progress.json}"
  _uidp=$(ota_progress_uid_path)
  _userp=$(ota_progress_user_path)
  _best=""
  _best_m=0
  for _c in "$_primary" "$_uidp" "$_userp"; do
    [ -f "$_c" ] || continue
    [ -r "$_c" ] || continue
    _m=$(stat -c %Y "$_c" 2>/dev/null || echo 0)
    if [ "$_m" -ge "$_best_m" ]; then
      _best_m=$_m
      _best=$_c
    fi
  done
  printf '%s\n' "$_best"
}
