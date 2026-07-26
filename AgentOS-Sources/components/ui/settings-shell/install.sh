#!/bin/sh
# settings-shell 0.3.8 — panel Categories 硬修 + overlay 落地 + product entry
# Does NOT apt-install gnome-control-center (would clobber AgentOS fork).
# CRITICAL: user-facing 「设置」 must open AgentOS fork, not Ubuntu stock.
# 0.3.6: always land agentos-settings wrapper (x.0.1 open-fail fix)
# 0.3.7: GNOME46 CC requires panel Categories include
#   X-GNOME-Settings-Panel + (SystemSettings|PersonalizationSettings|AccountSettings|…)
#   Missing subcategory → Invalid categories → cc_shell_model assert → 设置闪退（宇 x.1.0 复现）
# 0.3.8: 无 stock 目标时 install i18n overlay 面板 .desktop（电源与睡眠等侧栏可见）
# 禁止宇热修；只走 tip / OTA / bake。
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_REGISTRY_DIR:-/usr/share/agentos-x/ui/settings-shell}"
CC_PREFIX="${AGENTOS_CONTROL_CENTER_PREFIX:-/opt/agentos-control-center}"
CC_SHARE_CANDIDATES="
${CC_PREFIX}/share/applications
/usr/local/share/applications
/usr/share/applications
"

echo "settings-shell 0.3.8 (Categories + overlay panel land · settings open · zh_CN)"

# Fix GNOME46 control-center panel desktop Categories (in-place).
# Valid: X-GNOME-Settings-Panel + one of System/Personalization/Account/Details/…
normalize_panel_categories_file() {
  f="$1"
  [ -f "$f" ] || return 0
  case "$f" in
    *panel.desktop) ;;
    *) return 0 ;;
  esac
  panel=$(grep -E '^X-GNOME-Settings-Panel=' "$f" 2>/dev/null | head -1 | cut -d= -f2- || true)
  # already valid subcategory?
  if grep -qE 'X-GNOME-(System|Personalization|Account|Details|Connectivity|Hardware)Settings' "$f" 2>/dev/null; then
    return 0
  fi
  case "$panel" in
    agentos)
      cat_line='Categories=GNOME;GTK;Settings;DesktopSettings;X-GNOME-Settings-Panel;X-GNOME-PersonalizationSettings;'
      ;;
    background|applications|notifications|search|multitasking|ubuntu|color)
      cat_line='Categories=GNOME;GTK;Settings;X-GNOME-Settings-Panel;X-GNOME-PersonalizationSettings;'
      ;;
    users|online-accounts)
      cat_line='Categories=GNOME;GTK;Settings;X-GNOME-Settings-Panel;X-GNOME-AccountSettings;'
      ;;
    # power/network/… → System hub (GNOME46 assert · 侧栏可见门禁)
    power|network|wifi|wwan|bluetooth|display|sound|keyboard|mouse|wacom|printers|removable-media|sharing|datetime|region|universal-access|privacy|location|camera|microphone|thunderbolt|diagnostics)
      cat_line='Categories=GNOME;GTK;Settings;X-GNOME-Settings-Panel;X-GNOME-SystemSettings;'
      ;;
    *)
      cat_line='Categories=GNOME;GTK;Settings;X-GNOME-Settings-Panel;X-GNOME-SystemSettings;'
      ;;
  esac
  if grep -q '^Categories=' "$f" 2>/dev/null; then
    sed -i "s|^Categories=.*|${cat_line}|" "$f" 2>/dev/null || true
  else
    echo "$cat_line" >> "$f"
  fi
  echo "OK Categories → $(basename "$f")"
}

normalize_all_panel_categories() {
  dir="$1"
  [ -d "$dir" ] || return 0
  for f in "$dir"/gnome-*-panel.desktop; do
    [ -f "$f" ] || continue
    normalize_panel_categories_file "$f"
  done
}

if [ "$(id -u)" -eq 0 ] && command -v apt-get >/dev/null 2>&1; then
  if [ "${AGENTOS_INSTALL_YARU_THEME:-1}" = "1" ]; then
    if ! dpkg -s yaru-theme-gtk >/dev/null 2>&1; then
      DEBIAN_FRONTEND=noninteractive apt-get install -y yaru-theme-gtk yaru-theme-icon || true
    fi
  fi
fi

if [ ! -x "${CC_PREFIX}/bin/agentos-control-center" ] \
  && ! command -v agentos-settings >/dev/null 2>&1 \
  && ! command -v gnome-control-center >/dev/null 2>&1; then
  echo "WARN: no control-center binary found." >&2
fi

# Merge Name[zh_CN]/Comment[zh_CN] into an existing desktop file (in place).
merge_zh_desktop() {
  target="$1"
  overlay="$2"
  [ -f "$target" ] && [ -f "$overlay" ] || return 1
  name_zh=$(grep -E '^Name\[zh_CN\]=' "$overlay" | head -1 | cut -d= -f2-)
  comment_zh=$(grep -E '^Comment\[zh_CN\]=' "$overlay" | head -1 | cut -d= -f2-)
  name_en=$(grep -E '^Name=' "$overlay" | head -1 | cut -d= -f2-)
  comment_en=$(grep -E '^Comment=' "$overlay" | head -1 | cut -d= -f2-)
  hide_ov=$(grep -E '^Hidden=' "$overlay" | head -1 | cut -d= -f2-)
  [ -n "$name_zh" ] || [ -n "$name_en" ] || [ -n "$hide_ov" ] || return 0
  # strip existing Name[zh_CN]/Comment[zh_CN]/optional Name/Comment if overlay provides EN
  tmp=$(mktemp)
  grep -vE '^(Name\[zh_CN\]|Comment\[zh_CN\]|Hidden)=' "$target" > "$tmp" || true
  # insert after first Name= line
  awk -v nz="$name_zh" -v cz="$comment_zh" -v ne="$name_en" -v ce="$comment_en" -v hid="$hide_ov" '
    BEGIN{done=0}
    /^Name=/ && !done {
      if (ne != "") print "Name=" ne
      else print
      if (nz != "") print "Name[zh_CN]=" nz
      if (ce != "") print "Comment=" ce
      if (cz != "") print "Comment[zh_CN]=" cz
      if (hid != "") print "Hidden=" hid
      done=1
      next
    }
    /^Comment=/ && done { next }
    {print}
    END{
      if(!done){
        if (ne != "") print "Name=" ne
        if (nz != "") print "Name[zh_CN]=" nz
        if (ce != "") print "Comment=" ce
        if (cz != "") print "Comment[zh_CN]=" cz
        if (hid != "") print "Hidden=" hid
      }
    }
  ' "$tmp" > "$target"
  rm -f "$tmp"
  # AgentOS fork: prefer agentos-control-center binary in Exec
  if [ -x "${CC_PREFIX}/bin/agentos-control-center" ]; then
    sed -i \
      -e 's|^Exec=gnome-control-center|Exec=agentos-control-center|' \
      -e 's|^Exec=/usr/bin/gnome-control-center|Exec=agentos-control-center|' \
      "$target" 2>/dev/null || true
  fi
  return 0
}

# Product entry: 「设置」→ agentos-settings
# x.0.1 事故：仅当 CC 已存在才写 wrapper → app-entry Exec=agentos-settings 无命令 → 设置打不开
# 修复：始终落地 wrapper（多路径解析 CC）；无二进制时可读报错，不静默 127
force_agentos_settings_entry() {
  [ "$(id -u)" -eq 0 ] || return 0
  mkdir -p /usr/local/bin /usr/local/share/applications

  # Shared launcher body: prefer fork, then stock g-c-c
  cat >/usr/local/bin/agentos-settings <<'W'
#!/bin/bash
# AgentOS Settings launcher (settings-shell) — must open or explain failure
set -euo pipefail
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
_CC_CANDIDATES=(
  "/opt/agentos-control-center/bin/agentos-control-center"
  "/usr/lib/agentos-control-center/bin/agentos-control-center"
  "/usr/local/lib/agentos-control-center/bin/agentos-control-center"
)
for _c in "${_CC_CANDIDATES[@]}"; do
  if [ -x "$_c" ]; then
    exec "$_c" "$@"
  fi
done
# Stock Ubuntu control-center (last resort — product prefers fork)
if [ -x /usr/bin/gnome-control-center ] \
  && [ "$(readlink -f /usr/bin/gnome-control-center 2>/dev/null || true)" != "$(readlink -f /usr/local/bin/gnome-control-center 2>/dev/null || true)" ]; then
  exec /usr/bin/gnome-control-center "$@"
fi
# Avoid recursive loop if /usr/bin is a symlink into our wrapper
if command -v gnome-control-center >/dev/null 2>&1; then
  _g="$(command -v gnome-control-center)"
  case "$_g" in
    /usr/local/bin/*) ;;
    *) [ -x "$_g" ] && exec "$_g" "$@" ;;
  esac
fi
_msg="AgentOS 设置无法启动：未找到 agentos-control-center（应在 /opt/agentos-control-center/bin/）。请 OTA 重装 UI/CC 或联系支持。"
if command -v zenity >/dev/null 2>&1; then
  zenity --error --title="系统设置" --text="$_msg" 2>/dev/null || true
elif command -v notify-send >/dev/null 2>&1; then
  notify-send "系统设置" "$_msg" 2>/dev/null || true
fi
echo "$_msg" >&2
exit 127
W

  cat >/usr/local/bin/agentos-control-center <<'W'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
if [ -x /opt/agentos-control-center/bin/agentos-control-center ]; then
  exec /opt/agentos-control-center/bin/agentos-control-center "$@"
fi
# Delegate to agentos-settings resolution (same binaries)
exec /usr/local/bin/agentos-settings "$@"
W

  cat >/usr/local/bin/gnome-control-center <<'W'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
if [ -x /opt/agentos-control-center/bin/agentos-control-center ]; then
  exec /opt/agentos-control-center/bin/agentos-control-center "$@"
fi
# Real stock binary (avoid recursion into this wrapper)
if [ -x /usr/bin/gnome-control-center ] && [ ! -L /usr/bin/gnome-control-center ]; then
  # If /usr/bin is not our wrapper path
  case "$(readlink -f /usr/bin/gnome-control-center 2>/dev/null || echo /usr/bin/gnome-control-center)" in
    /usr/local/bin/*) ;;
    *) exec /usr/bin/gnome-control-center "$@" ;;
  esac
fi
exec /usr/local/bin/agentos-settings "$@"
W

  chmod 755 /usr/local/bin/agentos-control-center /usr/local/bin/agentos-settings \
    /usr/local/bin/gnome-control-center

  cat >/usr/local/share/applications/org.gnome.Settings.desktop <<'DESK'
[Desktop Entry]
Name=Settings
Name[zh_CN]=设置
Comment=AgentOS System Settings
Comment[zh_CN]=AgentOS 系统设置
Exec=agentos-settings
TryExec=agentos-settings
Icon=org.gnome.Settings
Terminal=false
Type=Application
StartupNotify=true
Categories=GNOME;GTK;Settings;
OnlyShowIn=GNOME;Unity;
Keywords=Preferences;Settings;设置;系统设置;
DESK
  cat >/usr/local/share/applications/agentos-settings.desktop <<'DESK'
[Desktop Entry]
Type=Application
Name=Settings
Name[zh_CN]=系统设置
Comment=AgentOS System Settings
Comment[zh_CN]=AgentOS 系统设置
Exec=agentos-settings
TryExec=agentos-settings
Icon=org.gnome.Settings
Terminal=false
Categories=Settings;GNOME;GTK;
StartupNotify=true
Keywords=preferences;设置;系统设置;
DESK
  if [ -f /usr/share/applications/org.gnome.Settings.desktop ]; then
    sed -i \
      -e 's|^Exec=.*|Exec=agentos-settings|' \
      -e 's|^TryExec=.*|TryExec=agentos-settings|' \
      /usr/share/applications/org.gnome.Settings.desktop 2>/dev/null || true
  fi
  # app-entry-kit template may install without TryExec
  if [ -f /usr/share/applications/agentos-settings.desktop ]; then
    sed -i \
      -e 's|^Exec=.*|Exec=agentos-settings|' \
      -e '/^TryExec=/d' \
      /usr/share/applications/agentos-settings.desktop 2>/dev/null || true
    grep -q '^TryExec=' /usr/share/applications/agentos-settings.desktop 2>/dev/null \
      || echo 'TryExec=agentos-settings' >> /usr/share/applications/agentos-settings.desktop
  fi
  for d in ${CC_PREFIX}/share/applications /usr/local/share/applications /usr/share/applications; do
    f="$d/gnome-agentos-panel.desktop"
    [ -f "$f" ] || continue
    sed -i \
      -e 's|^Exec=.*|Exec=agentos-control-center agentos|' \
      -e 's|X-GNOME-SystemSettings|X-GNOME-PersonalizationSettings|g' \
      -e 's|^Categories=.*|Categories=GNOME;GTK;Settings;DesktopSettings;X-GNOME-Settings-Panel;X-GNOME-PersonalizationSettings;|' \
      "$f" 2>/dev/null || true
  done
  if command -v glib-compile-schemas >/dev/null 2>&1 \
    && [ -d "${CC_PREFIX}/share/glib-2.0/schemas" ]; then
    glib-compile-schemas "${CC_PREFIX}/share/glib-2.0/schemas" 2>/dev/null || true
  fi
  command -v update-desktop-database >/dev/null \
    && update-desktop-database /usr/local/share/applications 2>/dev/null || true
  if [ -x "${CC_PREFIX}/bin/agentos-control-center" ]; then
    echo "OK: product entry forced → agentos-settings (CC=${CC_PREFIX})"
  else
    echo "WARN: agentos-settings wrapper installed but CC binary missing at ${CC_PREFIX}/bin — bake must land control-center" >&2
  fi
}

if [ "$(id -u)" -eq 0 ]; then
  mkdir -p "$DEST/schemas" "$DEST/i18n/zh_CN" "$DEST/i18n/locale"

  # Always land package metadata (AGPK_MANIFEST) for OTA/audit — never omit
  if [ -f "$HERE/AGPK_MANIFEST.json" ] || [ -f "$HERE/AGPK_MANIFEST.json" ]; then
    _mf="$HERE/AGPK_MANIFEST.json"
    [ -f "$_mf" ] || _mf="$HERE/AGPK_MANIFEST.json"
    install -m 0644 "$_mf" "$DEST/AGPK_MANIFEST.json"
  fi
  for _doc in ADAPTATION.md README.md; do
    if [ -f "$HERE/$_doc" ]; then install -m 0644 "$HERE/$_doc" "$DEST/$_doc"; fi
    if [ -f "$HERE/$_doc" ]; then install -m 0644 "$HERE/$_doc" "$DEST/$_doc"; fi
  done 2>/dev/null || true

  install -m 644 "$HERE/panel-registry.json" "$DEST/panel-registry.json"
  install -m 644 "$HERE/schemas/panel.schema.json" "$DEST/schemas/panel.schema.json" 2>/dev/null || true

  # gettext .mo
  DOMAIN_MO="gnome-control-center-2.0.mo"
  MO_SRC=""
  if [ -f "$HERE/i18n/locale/zh_CN/LC_MESSAGES/${DOMAIN_MO}" ]; then
    MO_SRC="$HERE/i18n/locale/zh_CN/LC_MESSAGES/${DOMAIN_MO}"
  elif [ -f "/usr/share/locale-langpack/zh_CN/LC_MESSAGES/${DOMAIN_MO}" ]; then
    MO_SRC="/usr/share/locale-langpack/zh_CN/LC_MESSAGES/${DOMAIN_MO}"
  fi
  if [ -n "$MO_SRC" ] && [ -d "${CC_PREFIX}/share" ]; then
    mkdir -p "${CC_PREFIX}/share/locale/zh_CN/LC_MESSAGES"
    install -m 644 "$MO_SRC" "${CC_PREFIX}/share/locale/zh_CN/LC_MESSAGES/${DOMAIN_MO}"
    echo "OK: gettext ${DOMAIN_MO} → ${CC_PREFIX}/share/locale/"
  fi

  if [ -d "$HERE/i18n/zh_CN" ]; then
    cp -a "$HERE/i18n/zh_CN/." "$DEST/i18n/zh_CN/"
    TARGET=""
    for c in $CC_SHARE_CANDIDATES; do
      if [ -d "$c" ]; then TARGET="$c"; break; fi
    done
    if [ -n "$TARGET" ]; then
      # Prefer restoring from Ubuntu stock under /usr/share/applications when target is broken
      STOCK=/usr/share/applications
      for f in "$HERE"/i18n/zh_CN/*.desktop; do
        [ -f "$f" ] || continue
        base=$(basename "$f")
        tgt="$TARGET/$base"
        # If target missing or lacks proper Categories subcategory, restore from stock first
        if [ -f "$STOCK/$base" ]; then
          if [ ! -f "$tgt" ] || ! grep -q 'X-GNOME-.*Settings' "$tgt" 2>/dev/null; then
            install -m 644 "$STOCK/$base" "$tgt"
            echo "restored stock → $tgt"
          fi
        fi
        # agentos panel: if no stock-quality file, allow overlay install once
        if [ "$base" = "gnome-agentos-panel.desktop" ]; then
          if [ ! -f "$tgt" ] || ! grep -q 'X-GNOME-Settings-Panel=agentos' "$tgt" 2>/dev/null; then
            # v2.2: system-update-entry (not retired settings-panel-system-ota)
            _SUE=""
            for _c in \
              "$HERE/../../../deploy/ota/system-update-entry/gnome-agentos-panel.desktop" \
              "/usr/share/agentos-x/system-update-entry/gnome-agentos-panel.desktop"
            do
              [ -f "$_c" ] && _SUE="$_c" && break
            done
            if [ -n "$_SUE" ]; then
              install -m 644 "$_SUE" "$tgt"
            else
              install -m 644 "$f" "$tgt"
            fi
          fi
          # agentos panel must stay TOP-LEVEL (Personalization), never System hub remap
          if [ "$base" = "gnome-agentos-panel.desktop" ] \
            || grep -q 'X-GNOME-Settings-Panel=agentos' "$tgt" 2>/dev/null; then
            sed -i \
              -e 's|X-GNOME-SystemSettings|X-GNOME-PersonalizationSettings|g' \
              -e 's|^Categories=.*|Categories=GNOME;GTK;Settings;DesktopSettings;X-GNOME-Settings-Panel;X-GNOME-PersonalizationSettings;|' \
              "$tgt" || true
          elif ! grep -q 'X-GNOME-SystemSettings\|X-GNOME-PersonalizationSettings\|X-GNOME-DetailsSettings' "$tgt"; then
            sed -i 's|^Categories=.*|Categories=GNOME;GTK;Settings;DesktopSettings;X-GNOME-Settings-Panel;X-GNOME-PersonalizationSettings;|' "$tgt" || true
          fi
          if ! grep -q '^X-GNOME-Settings-Panel=' "$tgt"; then
            echo "X-GNOME-Settings-Panel=agentos" >> "$tgt"
          fi
        fi
        if [ -f "$tgt" ]; then
          merge_zh_desktop "$tgt" "$f" && echo "merged zh_CN → $base" || echo "SKIP merge $base"
        elif grep -qE '^X-GNOME-Settings-Panel=' "$f" 2>/dev/null; then
          # 0.3.8: 无 stock 目标时仍落地面板 desktop（侧栏可见前提；仍需 CC 编入对应 panel 模块）
          install -m 644 "$f" "$tgt"
          normalize_panel_categories_file "$tgt"
          # Exec → agentos-control-center when fork present
          if [ -x "${CC_PREFIX}/bin/agentos-control-center" ]; then
            sed -i \
              -e 's|^Exec=gnome-control-center|Exec=agentos-control-center|' \
              -e 's|^Exec=/usr/bin/gnome-control-center|Exec=agentos-control-center|' \
              "$tgt" 2>/dev/null || true
          fi
          echo "installed overlay panel desktop → $tgt"
        else
          echo "NOTE: no target for $base (panel not present)"
        fi
      done
      # 0.3.7+: normalize ALL panel Categories (not only agentos) — CC crash gate
      normalize_all_panel_categories "$TARGET"
      command -v update-desktop-database >/dev/null && update-desktop-database "$TARGET" 2>/dev/null || true
      echo "zh_CN merge done → $TARGET"
    fi
  fi
  # Always normalize CC share even if i18n dir missing
  for c in $CC_SHARE_CANDIDATES; do
    [ -d "$c" ] && normalize_all_panel_categories "$c"
  done
  force_agentos_settings_entry
  echo "registry → $DEST"
else
  echo "non-root: skipped system install"
fi

if command -v agentos-settings >/dev/null 2>&1 || [ -x "${CC_PREFIX}/bin/agentos-control-center" ]; then
  echo "OK: control-center binary present"
fi
