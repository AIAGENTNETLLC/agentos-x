#!/usr/bin/env bash
# AgentOS X Desktop · systemd enable 硬门禁（烤盘末 + 装盘后共用）
#
# 用法：
#   ROOTFS=/path/to/rootfs bash assert-desktop-systemd-enable.sh assert
#   ROOTFS=/path/to/rootfs bash assert-desktop-systemd-enable.sh enable   # 再 assert
#   ROOTFS=/  bash assert-desktop-systemd-enable.sh enable               # 装盘 chroot 内
#
# MODE=assert（默认）| enable
# 失败 exit 1 · 禁止 soft-skip
set -euo pipefail

MODE="${1:-${AGENTOS_SYSTEMD_MODE:-assert}}"
ROOTFS="${ROOTFS:-}"
[ -n "$ROOTFS" ] || { echo "ERR: ROOTFS required" >&2; exit 1; }
# 允许 ROOTFS=/ （装盘 chroot）
if [ "$ROOTFS" != "/" ]; then
  [ -d "$ROOTFS" ] || { echo "ERR: ROOTFS not a dir: $ROOTFS" >&2; exit 1; }
fi

log() { echo "[assert-desktop-systemd] $*"; }
die() { echo "[assert-desktop-systemd][ERR] $*" >&2; exit 1; }

# Path under rootfs
R() {
  local p="$1"
  if [ "$ROOTFS" = "/" ]; then
    printf '%s\n' "$p"
  else
    printf '%s%s\n' "${ROOTFS%/}" "$p"
  fi
}

# Resolve unit file path (etc then lib/usr)
find_unit() {
  local name="$1"
  local f
  for f in \
    "$(R "/etc/systemd/system/$name")" \
    "$(R "/lib/systemd/system/$name")" \
    "$(R "/usr/lib/systemd/system/$name")"
  do
    if [ -e "$f" ] || [ -L "$f" ]; then
      printf '%s\n' "$f"
      return 0
    fi
  done
  return 1
}

# True if unit is enabled: symlink in any *.wants/ or default.target alias, or display-manager
is_enabled() {
  local name="$1"
  local base wants
  base="${name%.service}"
  base="${base%.timer}"
  # direct wants links
  for wants in multi-user.target.wants graphical.target.wants timers.target.wants; do
    if [ -L "$(R "/etc/systemd/system/$wants/$name")" ]; then
      return 0
    fi
  done
  # display-manager.service alias → gdm
  if [ "$name" = "gdm.service" ] || [ "$name" = "gdm3.service" ]; then
    local dm
    dm="$(R /etc/systemd/system/display-manager.service)"
    if [ -L "$dm" ] || [ -e "$dm" ]; then
      local tgt
      tgt=$(readlink "$dm" 2>/dev/null || true)
      case "$tgt" in
        *gdm.service|*gdm3.service|gdm.service|gdm3.service) return 0 ;;
      esac
      # absolute or relative containing gdm
      if printf '%s' "$tgt" | grep -Eq 'gdm3?\.service'; then
        return 0
      fi
    fi
    if [ -L "$(R /etc/systemd/system/graphical.target.wants/gdm.service)" ] \
      || [ -L "$(R /etc/systemd/system/graphical.target.wants/gdm3.service)" ]; then
      return 0
    fi
  fi
  return 1
}

enable_unit() {
  local name="$1"
  local unit_path wants_dir link_name
  unit_path=$(find_unit "$name") || die "unit file missing for enable: $name"

  # Prefer systemctl --root when available (correct WantedBy resolution)
  if command -v systemctl >/dev/null 2>&1 && [ "$ROOTFS" != "/" ]; then
    if systemctl --root="$ROOTFS" enable "$name" 2>/dev/null; then
      log "enable $name via systemctl --root"
      return 0
    fi
  fi
  if [ "$ROOTFS" = "/" ] && command -v systemctl >/dev/null 2>&1; then
    if systemctl enable "$name" 2>/dev/null; then
      log "enable $name via systemctl"
      return 0
    fi
  fi

  # Fallback: parse WantedBy= from unit and symlink
  local wantedby
  wantedby=$(grep -E '^WantedBy=' "$unit_path" 2>/dev/null | head -1 | cut -d= -f2- | tr ' ' '\n' | head -1 || true)
  [ -n "$wantedby" ] || wantedby=multi-user.target
  wants_dir="$(R "/etc/systemd/system/${wantedby}.wants")"
  mkdir -p "$wants_dir"
  # Relative link into wants (systemd style)
  if [ -f "$(R "/etc/systemd/system/$name")" ] || [ -L "$(R "/etc/systemd/system/$name")" ]; then
    ln -sfn "../$name" "$wants_dir/$name"
  else
    # point to lib path with absolute path (acceptable for assert)
    ln -sfn "$unit_path" "$wants_dir/$name"
  fi
  log "enable $name via wants symlink → ${wantedby}.wants"
}

set_default_graphical() {
  local dt gt
  gt=$(find_unit graphical.target) || die "graphical.target unit missing"
  mkdir -p "$(R /etc/systemd/system)"
  # Prefer relative to lib if possible
  if [ -e "$(R /lib/systemd/system/graphical.target)" ]; then
    ln -sfn /lib/systemd/system/graphical.target "$(R /etc/systemd/system/default.target)"
  elif [ -e "$(R /usr/lib/systemd/system/graphical.target)" ]; then
    ln -sfn /usr/lib/systemd/system/graphical.target "$(R /etc/systemd/system/default.target)"
  else
    ln -sfn "$gt" "$(R /etc/systemd/system/default.target)"
  fi
  log "default.target → graphical.target"
}

assert_default_graphical() {
  local dt tgt
  dt="$(R /etc/systemd/system/default.target)"
  [ -L "$dt" ] || [ -e "$dt" ] || die "default.target missing (not set to graphical)"
  tgt=$(readlink "$dt" 2>/dev/null || true)
  printf '%s' "$tgt" | grep -q 'graphical.target' \
    || die "default.target must → graphical.target (got: ${tgt:-unset})"
  log "OK default.target → graphical"
}

enable_gdm() {
  # Prefer gdm.service (Ubuntu gdm3 package ships this name)
  if find_unit gdm.service >/dev/null 2>&1; then
    enable_unit gdm.service
    mkdir -p "$(R /etc/systemd/system)"
    if [ -e "$(R /lib/systemd/system/gdm.service)" ]; then
      ln -sfn /lib/systemd/system/gdm.service "$(R /etc/systemd/system/display-manager.service)"
    elif [ -e "$(R /usr/lib/systemd/system/gdm.service)" ]; then
      ln -sfn /usr/lib/systemd/system/gdm.service "$(R /etc/systemd/system/display-manager.service)"
    else
      local up
      up=$(find_unit gdm.service)
      ln -sfn "$up" "$(R /etc/systemd/system/display-manager.service)"
    fi
    return 0
  fi
  if find_unit gdm3.service >/dev/null 2>&1; then
    enable_unit gdm3.service
    mkdir -p "$(R /etc/systemd/system)"
    local up
    up=$(find_unit gdm3.service)
    ln -sfn "$up" "$(R /etc/systemd/system/display-manager.service)"
    return 0
  fi
  die "neither gdm.service nor gdm3.service unit present — cannot enable display manager"
}

assert_gdm() {
  if is_enabled gdm.service || is_enabled gdm3.service; then
    log "OK gdm/display-manager enabled"
    return 0
  fi
  die "gdm.service/gdm3.service not enabled (no wants / display-manager alias)"
}

assert_unit_enabled() {
  local name="$1"
  is_enabled "$name" || die "required unit not enabled: $name"
  log "OK enabled $name"
}

# ── required Desktop product units ──────────────────────────────────────────
# agentx-api.service REQUIRED：原生 UI（模型配置 LLM）依赖 127.0.0.1:18086 IPC
# 去 web HTML 控制台 ≠ 关 api（事故 2026-07-28：误 disable → 模型配置「连不上」）
REQUIRED_MULTI_USER=(
  NetworkManager.service
  agentx-daemon.service
  agentx-api.service
)

do_enable() {
  log "MODE=enable ROOTFS=$ROOTFS"
  # NetworkManager may live only under lib
  enable_unit NetworkManager.service
  enable_unit agentx-daemon.service
  # Native IPC for LLM config / product UI (not HTML shell)
  if find_unit agentx-api.service >/dev/null 2>&1; then
    enable_unit agentx-api.service
  else
    die "agentx-api.service unit missing — required for Desktop native UI"
  fi
  # optional but attempt
  if find_unit office-suite-api.service >/dev/null 2>&1; then
    enable_unit office-suite-api.service || true
  fi
  if find_unit agentx-notify-poll.timer >/dev/null 2>&1; then
    enable_unit agentx-notify-poll.timer || true
  fi
  enable_gdm
  set_default_graphical
}

do_assert() {
  log "MODE=assert ROOTFS=$ROOTFS"
  assert_default_graphical
  assert_gdm
  local u
  for u in "${REQUIRED_MULTI_USER[@]}"; do
    assert_unit_enabled "$u"
  done
  log "DESKTOP_SYSTEMD_ENABLE_PASS"
}

case "$MODE" in
  enable)
    do_enable
    do_assert
    ;;
  assert)
    do_assert
    ;;
  *)
    die "unknown MODE=$MODE (assert|enable)"
    ;;
esac
