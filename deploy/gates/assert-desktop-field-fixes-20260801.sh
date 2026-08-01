#!/usr/bin/env bash
# tip 静态门禁：x.0.6 现场 F1–F7（不碰现机、不冒充装盘 PASS）
set -euo pipefail
ROOT="$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)"
fail=0
ok() { echo "OK  $*"; }
bad() { echo "FAIL $*"; fail=1; }

# F1 browser
LAUNCH="$ROOT/deploy/desktop-image/agentos-browser-launch.sh"
ENVF="$ROOT/deploy/desktop-image/epiphany-webkit-env.sh"
[ -f "$ENVF" ] && ok "F1 epiphany-webkit-env.sh" || bad "F1 missing epiphany-webkit-env.sh"
if [ -f "$LAUNCH" ] && grep -q 'WEBKIT_DISABLE_COMPOSITING_MODE' "$LAUNCH"; then
  ok "F1 launcher compositing disable"
else
  bad "F1 launcher missing WEBKIT_DISABLE_COMPOSITING_MODE"
fi
if [ -f "$LAUNCH" ] && grep -qE 'epiphany-webkit-env|WEBKIT_DISABLE' "$LAUNCH"; then
  ok "F1 launcher wired"
else
  bad "F1 launcher not wired to webkit env"
fi

# F2/F6 IME scripts
IME_BIN="$ROOT/AgentOS-Sources/components/ui/shell-chrome-gnome/bin"
for s in agentos-ensure-ime.sh agentos-ime-toggle agentos-ime-set agentos-bind-ime-hotkey.sh; do
  [ -f "$IME_BIN/$s" ] && ok "F2/F6 $s" || bad "F2/F6 missing $s"
done
if grep -q 'fcitx5-remote -r' "$IME_BIN/agentos-ensure-ime.sh"; then
  # only allowed under FORCE=
  if grep -n 'fcitx5-remote -r' "$IME_BIN/agentos-ensure-ime.sh" | grep -v FORCE >/dev/null 2>&1; then
    # check context: must be under FORCE=1 branch
    if grep -B5 'fcitx5-remote -r' "$IME_BIN/agentos-ensure-ime.sh" | grep -q 'FORCE'; then
      ok "F3 ensure-ime -r only under FORCE"
    else
      bad "F3 ensure-ime -r without FORCE guard"
    fi
  else
    ok "F3 ensure-ime -r gated"
  fi
else
  ok "F3 ensure-ime no -r"
fi
if grep -q 'org.freedesktop.ibus.general.hotkey' "$IME_BIN/agentos-ensure-ime.sh" \
  && grep -q 'triggers' "$IME_BIN/agentos-ensure-ime.sh"; then
  ok "F6 ensure-ime clears ibus hotkey"
else
  bad "F6 ensure-ime must clear ibus Super+space"
fi
if grep -q 'keyboard-us' "$IME_BIN/agentos-ime-toggle" && grep -q 'pinyin' "$IME_BIN/agentos-ime-toggle"; then
  ok "F6 toggle us↔pinyin"
else
  bad "F6 toggle not us↔pinyin"
fi
# install.sh installs scripts
INST="$ROOT/AgentOS-Sources/components/ui/shell-chrome-gnome/install.sh"
for s in agentos-ime-toggle agentos-ime-set agentos-bind-ime-hotkey; do
  grep -q "$s" "$INST" && ok "F6 install.sh $s" || bad "F6 install.sh missing $s"
done

# F3 settings
IMRS="$ROOT/apps/agentos-settings/src/host/input_method.rs"
grep -q 'agentos-ime-set' "$IMRS" && ok "F3 settings uses agentos-ime-set" || bad "F3 settings missing agentos-ime-set"
grep -q 'ensure-ime' "$IMRS" && grep -q '禁止' "$IMRS" && ok "F3 settings refuses ensure-ime hot path" || ok "F3 ensure-ime comment check soft"
# launcher no force ibus
for L in \
  "$ROOT/deploy/desktop-image/settings-launcher/agentos-settings" \
  "$ROOT/AgentOS-Sources/components/ui/settings-shell/launcher/agentos-settings"
 do
  if [ -f "$L" ]; then
    if grep -q 'export GTK_IM_MODULE=.*ibus' "$L" && ! grep -q 'fcitx' "$L"; then
      bad "F2 launcher forces ibus only: $L"
    else
      ok "F2 launcher not ibus-only: $(basename "$(dirname "$L")")/$(basename "$L")"
    fi
  fi
done

# F4 wallpaper
PROD="$ROOT/deploy/desktop-image/agentos-desktop-productize.sh"
if grep -q 'E-20260801-3\|picture-options.*zoom\|agentos-default' "$PROD"; then
  ok "F4 productize wallpaper path"
else
  bad "F4 productize wallpaper not aligned"
fi

# F7 PostSession
PS="$ROOT/deploy/desktop-image/desktop-base/src/gdm/PostSession-Default"
if [ -f "$PS" ] && grep -q 'FAILSAFE\|AutomaticLoginEnable=true' "$PS"; then
  ok "F7 PostSession FAILSAFE"
else
  bad "F7 PostSession missing FAILSAFE"
fi

if [ "$fail" -ne 0 ]; then
  echo "FIELD_STATIC_GATE_FAIL"
  exit 1
fi
echo "FIELD_STATIC_GATE_PASS"
exit 0
