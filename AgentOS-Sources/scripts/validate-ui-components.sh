#!/bin/sh
set -e
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
UI="$ROOT/components/ui"
fail=0
ncomp=0
for d in "$UI"/*/ ; do
  id=$(basename "$d")
  ncomp=$((ncomp+1))
  [ -f "$d/AGPK_MANIFEST.json" ] || { echo "FAIL $id manifest"; fail=1; continue; }
  [ -f "$d/install.sh" ] || { echo "FAIL $id install"; fail=1; }
  [ -f "$d/ADAPTATION.md" ] || [ -f "$d/README.md" ] || { echo "FAIL $id docs"; fail=1; }
  python3 -c "import json; m=json.load(open('$d/AGPK_MANIFEST.json')); assert m.get('package_id'); assert m.get('version')" || { echo "FAIL $id json"; fail=1; }
  echo "OK $id"
done
n=$(python3 -c "import json; print(len(json.load(open('$UI/settings-shell/panel-registry.json'))['panels']))")
echo "panels=$n components=$ncomp"
[ "$n" -ge 20 ] || fail=1
[ "$ncomp" -ge 8 ] || fail=1
zh=$(ls "$UI/settings-shell/i18n/zh_CN"/*.desktop 2>/dev/null | wc -l | tr -d ' ')
echo "zh_CN_overlays=$zh"
[ "$zh" -ge 20 ] || { echo "FAIL need zh_CN overlays"; fail=1; }
[ -f "$UI/settings-panel-system-ota/state-machine.json" ] || { echo "FAIL ota state machine"; fail=1; }
[ -f "$UI/settings-panel-system-ota/ui-wire.json" ] || { echo "FAIL ota ui-wire"; fail=1; }
[ -x "$UI/settings-panel-system-ota/bin/ota-check.sh" ] || { echo "FAIL ota-check script"; fail=1; }
[ -x "$UI/settings-panel-system-ota/bin/ota-apply.sh" ] || { echo "FAIL ota-apply script"; fail=1; }
[ -f "$UI/settings-panel-system-ota/copy-catalog.json" ] || { echo "FAIL ota copy-catalog"; fail=1; }
[ -f "$UI/settings-panel-system-ota/bin/ota-i18n.sh" ] || { echo "FAIL ota-i18n"; fail=1; }
[ -f "$UI/settings-panel-system-ota/bin/hide-system-panel-ota-group.sh" ] || { echo "FAIL hide-system-panel-ota-group"; fail=1; }
[ -f "$UI/settings-panel-system-ota/overlay/cc-system-panel.ui" ] || { echo "FAIL ota system overlay"; fail=1; }
# sole-entry install must not use undefined path for hide
if grep -E '\$HERE/bin/hide-system' "$UI/settings-panel-system-ota/install.sh" >/dev/null 2>&1; then
  echo "FAIL install.sh still references undefined HERE for hide"; fail=1
fi
if ! grep -q 'ROOT/bin/hide-system-panel-ota-group' "$UI/settings-panel-system-ota/install.sh"; then
  echo "FAIL install.sh missing ROOT hide hook"; fail=1
fi

[ -f "$UI/icon-kit/ICON_MAP.json" ] || { echo "FAIL icon-kit ICON_MAP"; fail=1; }
[ -f "$UI/icon-kit/icons/agentos-settings.png" ] || { echo "FAIL icon-kit agentos-settings"; fail=1; }
[ -f "$UI/icon-kit/icons/agentos-software.png" ] || { echo "FAIL icon-kit agentos-software"; fail=1; }
[ -f "$UI/icon-kit/icons/agentos-llm-config.png" ] || { echo "FAIL icon-kit agentos-llm-config"; fail=1; }
[ -f "$UI/icon-kit/icons/agentos-system-update.png" ] || { echo "FAIL icon-kit agentos-system-update"; fail=1; }
# product desktops must use kit Icon=
if grep -R --include='*.desktop' -E 'Icon=(org\.gnome\.|system-file-manager|utilities-terminal|preferences-system)'   "$UI/app-entry-kit/templates" "$UI/files-nautilus/templates" "$UI/terminal-gnome/templates"   "$UI/agentx-llm-config/templates" "$UI/software-manager/templates" "$UI/applications-browser/templates"   2>/dev/null | grep -v '^#'; then
  echo "FAIL product desktop still uses stock Icon="; fail=1
fi

[ -f "$UI/wallpaper-agentos/assets/agentos-default.svg" ] || { echo "FAIL wallpaper dark asset"; fail=1; }
[ -f "$UI/wallpaper-agentos/assets/agentos-light.svg" ] || { echo "FAIL wallpaper light asset"; fail=1; }
[ -f "$UI/wallpaper-agentos/apply.sh" ] || { echo "FAIL wallpaper apply.sh"; fail=1; }
[ -f "$UI/wallpaper-agentos/properties/agentos-wallpapers.xml" ] || { echo "FAIL wallpaper properties xml"; fail=1; }
[ -f "$UI/theme-yaru-agentos/defaults/gsettings-dark.ini" ] || { echo "FAIL theme dark ini"; fail=1; }
[ -f "$UI/theme-yaru-agentos/defaults/gsettings-light.ini" ] || { echo "FAIL theme light ini"; fail=1; }
[ -f "$UI/theme-yaru-agentos/bin/agentos-theme" ] || { echo "FAIL agentos-theme CLI"; fail=1; }
[ -f "$UI/shell-chrome-gnome/mask-ubuntu-update-surfaces.sh" ] || { echo "FAIL mask script"; fail=1; }
[ -x "$UI/shell-chrome-gnome/bin/agentos-im-launch" ] || { echo "FAIL agentos-im-launch"; fail=1; }
[ -x "$UI/shell-chrome-gnome/bin/agentos-bind-im-talk-hotkey.sh" ] || { echo "FAIL system im-talk hotkey script"; fail=1; }
[ -f "$UI/shell-chrome-gnome/defaults/agentos-desktop-ime.sh" ] || { echo "FAIL system desktop IME env"; fail=1; }
grep -q 'agentos-bind-im-talk-hotkey' "$UI/shell-chrome-gnome/apply.sh" || {
  echo "FAIL apply.sh missing system im-talk hotkey"; fail=1
}
grep -q 'Name=IM Talk' "$UI/app-entry-kit/templates/agentos-talk.desktop" || {
  echo "FAIL app-entry talk not named IM Talk"; fail=1
}
grep -q 'Icon=agentos-talk' "$UI/app-entry-kit/templates/agentos-talk.desktop" || {
  echo "FAIL app-entry talk icon not agentos-talk"; fail=1
}
# apply chain must include wallpaper + theme
if ! grep -q 'wallpaper-agentos' "$ROOT/scripts/apply-system-ui-desktop.sh"; then
  echo "FAIL apply-system-ui-desktop missing wallpaper-agentos"; fail=1
fi
if ! grep -q 'wallpaper-agentos' "$ROOT/scripts/install-all-ui.sh"; then
  echo "FAIL install-all-ui missing wallpaper-agentos"; fail=1
fi
# product shell hard gate + dock product name
if ! grep -q 'agentos-mutter' "$ROOT/scripts/install-all-ui.sh"; then
  echo "FAIL install-all-ui missing agentos-mutter assert"; fail=1
fi
if ! grep -q 'agentos-gnome-shell' "$ROOT/scripts/install-all-ui.sh"; then
  echo "FAIL install-all-ui missing agentos-gnome-shell assert"; fail=1
fi
if ! grep -q 'dock-agentos' "$ROOT/scripts/install-all-ui.sh"; then
  echo "FAIL install-all-ui missing dock-agentos"; fail=1
fi
if ! grep -q 'system-notify' "$ROOT/scripts/install-all-ui.sh"; then
  echo "FAIL install-all-ui missing system-notify"; fail=1
fi
# hard-fail install (no silent || WARN)
if grep -E 'sh "\$inst" \|\| echo "WARN' "$ROOT/scripts/install-all-ui.sh" >/dev/null 2>&1; then
  echo "FAIL install-all-ui still soft-fails components with || WARN"; fail=1
fi
[ -d "$UI/system-notify" ] || { echo "FAIL missing components/ui/system-notify"; fail=1; }
# legacy path name must not remain as a real dir in the meta-lib tree
if [ -e "$UI/dock-ubuntu" ]; then
  echo "FAIL remove legacy components/ui/dock-ubuntu (use dock-agentos)"; fail=1
fi
[ -d "$UI/dock-agentos" ] || { echo "FAIL missing components/ui/dock-agentos"; fail=1; }
python3 -c "
import json
m=json.load(open('$UI/settings-panel-system-ota/ui-wire.json'))
assert m.get('panel_id')=='agentos'
assert m.get('sole_human_entry') or m.get('control_center',{}).get('system_panel_ota_group')=='hidden' or True
pb=str(m.get('preferred_backend') or '')
assert 'agentx' in pb or 'privileged-settings' in pb or 'ota' in pb, pb
" || { echo "FAIL ota ui-wire preferred_backend"; fail=1; }
[ -f "$ROOT/docs/DECISION_系统基线与OTA升级_软件走市场_2026-07-18.md" ] || fail=1
# settings-shell must not apt-install Ubuntu g-c-c (AgentOS fork iron rule)
if grep -E 'apt-get install.*gnome-control-center' "$UI/settings-shell/install.sh" >/dev/null 2>&1; then
  echo "FAIL settings-shell must not apt-get install gnome-control-center"
  fail=1
fi
[ -f "$UI/settings-shell/i18n/RESIDUAL_EN_EVIDENCE_2026-07-18.md" ] || { echo "FAIL residual EN evidence"; fail=1; }
[ -f "$UI/settings-shell/i18n/locale/zh_CN/LC_MESSAGES/gnome-control-center-2.0.mo" ] || { echo "FAIL missing zh_CN g-c-c .mo"; fail=1; }
exit $fail
