#!/usr/bin/env bash
# Structural + script gates for W1–W5 (L0–L7 gaps). Runnable on Mac without full ISO.
# Usage: bash gate-w1-w5-system-layers.sh [w1|w2|w3|w4|w5|all]
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
AX="$(cd "$SELF/../.." && pwd)"
WAVE="${1:-all}"
FAIL=0
pass() { echo "  PASS: $*"; }
fail() { echo "  FAIL: $*" >&2; FAIL=1; }

wave_match() {
  local w="$1"
  [ "$WAVE" = "all" ] || [ "$WAVE" = "$w" ]
}

# ── W1 ────────────────────────────────────────────────────────────────
if wave_match w1; then
  echo "=== W1 desktop/server base manufacture ==="
  DB="$AX/deploy/desktop-image/desktop-base"
  BD="$AX/deploy/desktop-image/build-desktop-iso.sh"
  # G-B1: no default ubuntu-desktop-minimal install main path
  if grep -E 'apt(-get)?\s+install.*ubuntu-desktop-minimal' "$BD" 2>/dev/null | grep -vq '^\s*#'; then
    # allow only in comments or ERR messages
    if grep -nE 'apt(-get)?\s+install[^\n]*ubuntu-desktop-minimal' "$BD" | grep -v '^\s*#' | grep -v 'ERR\|forbidden\|FORBIDDEN\|#'; then
      fail "build-desktop-iso still apt-installs ubuntu-desktop-minimal as main path"
    else
      pass "no apt install ubuntu-desktop-minimal main path"
    fi
  else
    pass "no apt install ubuntu-desktop-minimal main path"
  fi
  grep -q 'install-agentos-desktop-base.sh' "$BD" || fail "build-desktop-iso missing desktop-base install"
  [ -x "$DB/install-agentos-desktop-base.sh" ] || fail "install-agentos-desktop-base not executable"
  [ -x "$DB/adapt-agentos-desktop-base.sh" ] || fail "adapt missing"
  [ -x "$DB/assert-desktop-base.sh" ] || fail "assert missing"
  [ -f "$DB/package-set.list" ] || fail "package-set.list missing"
  grep -Eiq '^\s*ubuntu-desktop(-minimal)?\s*$' "$DB/package-set.list" && fail "meta in package-set" || pass "package-set has no meta"
  [ -x "$DB/agentos-disable-ubuntu-update-surface.sh" ] || fail "update-surface script missing in desktop-base"
  SB="$AX/deploy/server-image/server-base"
  [ -f "$SB/package-set.list" ] || fail "server package-set missing"
  [ -x "$SB/adapt-agentos-server-base.sh" ] || fail "server adapt missing"
  [ -x "$SB/assert-server-base.sh" ] || fail "server assert missing"
  grep -q 'server-base' "$AX/deploy/server-image/build-server-iso.sh" || fail "server bake not wired to server-base"
  grep -Eiq '^\s*(gdm3|gnome-shell|mutter|ubuntu-desktop)\s*$' "$SB/package-set.list" && fail "server list has desktop pkgs" || pass "server list headless"
  bash -n "$DB/install-agentos-desktop-base.sh"
  bash -n "$DB/adapt-agentos-desktop-base.sh"
  bash -n "$DB/assert-desktop-base.sh"
  bash -n "$SB/install-agentos-server-base.sh"
  bash -n "$SB/adapt-agentos-server-base.sh"
  bash -n "$SB/assert-server-base.sh"
  # dry adapt/assert on fake ROOTFS — NO hand-written stamps (anti-theater)
  FAKE=$(mktemp -d)
  mkdir -p "$FAKE/etc" "$FAKE/usr/share/agentos-x/server-base"
  echo "NAME=Ubuntu" >"$FAKE/etc/os-release"
  ROOTFS="$FAKE" bash "$SB/adapt-agentos-server-base.sh"
  [ -f "$FAKE/etc/agentx/server-base.manifest" ] || fail "server adapt did not write manifest"
  ROOTFS="$FAKE" bash "$SB/assert-server-base.sh" && pass "server adapt+assert dry ROOTFS (real adapt stamps)"
  # desktop: empty tree → assert MUST fail before adapt
  FAKE2=$(mktemp -d)
  mkdir -p "$FAKE2/etc"
  echo "NAME=Ubuntu" >"$FAKE2/etc/os-release"
  if ROOTFS="$FAKE2" bash "$DB/assert-desktop-base.sh" 2>/dev/null; then
    fail "assert-desktop-base must FAIL on empty rootfs"
  else
    pass "assert-desktop-base fails closed on empty rootfs"
  fi
  # real adapt (source overlays + stamps) then assert — no || true, no hand stamps
  if [ ! -f "$DB/src/scripts/apply-source-overlays.sh" ]; then
    fail "missing source overlays script"
  else
    ROOTFS="$FAKE2" bash "$DB/adapt-agentos-desktop-base.sh"
    AD_RC=$?
    if [ "$AD_RC" -ne 0 ]; then
      fail "adapt-agentos-desktop-base failed rc=$AD_RC on dry ROOTFS"
    else
      [ -f "$FAKE2/etc/agentx/desktop-base.manifest" ] || fail "adapt did not write desktop-base.manifest"
      [ -f "$FAKE2/etc/agentx/desktop-base.version" ] || fail "adapt did not write desktop-base.version"
      [ -f "$FAKE2/etc/agentos-release" ] || fail "adapt did not write agentos-release"
      grep -q 'manufactured=1' "$FAKE2/etc/agentx/desktop-base.manifest" || fail "manifest missing manufactured=1"
      ROOTFS="$FAKE2" bash "$DB/assert-desktop-base.sh" && pass "desktop adapt+assert dry ROOTFS (real adapt, no theater)"
    fi
  fi
  rm -rf "$FAKE" "$FAKE2"
  pass "bash -n desktop+server base scripts"
fi

# ── W2 ────────────────────────────────────────────────────────────────
if wave_match w2; then
  echo "=== W2 base-security penetrate fail-closed ==="
  BA="$AX/deploy/ota/base-apply.sh"
  ABS="$AX/deploy/base-security/apply-base-security.sh"
  PINS="$AX/deploy/base-security/package-pins.json"
  [ -f "$PINS" ] || fail "package-pins.json missing"
  python3 - "$PINS" <<'PY' || fail "pins empty"
import json,sys
p=json.load(open(sys.argv[1]))
n=len((p.get("packages") or {}).get("common") or [])+len((p.get("packages") or {}).get("desktop") or [])
assert n>=1, n
print("pins_ok", n, p.get("version"))
PY
  grep -q 'refuse stamp-only' "$BA" || fail "base-apply missing refuse stamp-only"
  bash -n "$BA" && bash -n "$ABS" && pass "bash -n base-apply + apply-base-security"
  # Drive SHIPPED base-apply.sh (not re-implemented logic): empty pool → non-zero
  STAGE=$(mktemp -d)
  mkdir -p "$STAGE/pool" "$STAGE/desktop-base"
  cp -a "$ABS" "$PINS" "$STAGE/"
  cp -a "$BA" "$STAGE/base-apply.sh"
  set +e
  OUT=$(AGENTOS_BASE_ALLOW_APT=0 BASE_SECURITY_DRY_RUN=0 bash "$STAGE/base-apply.sh" desktop 2>&1)
  RC=$?
  set -e
  echo "$OUT" | tail -5
  if [ "$RC" -eq 0 ]; then
    fail "shipped base-apply.sh exited 0 with empty pool (must fail-closed)"
  elif ! echo "$OUT" | grep -q 'no offline pool debs\|refuse stamp-only'; then
    fail "shipped base-apply.sh failed but not for empty-pool reason: $OUT"
  else
    pass "shipped base-apply.sh empty-pool hard-FAIL rc=$RC"
  fi
  rm -rf "$STAGE"
  # v2.2 tip OTA pack structural contract (build_runtime_ui_ota.sh)
  PACK="$AX/deploy/ota/build_runtime_ui_ota.sh"
  [ -x "$PACK" ] || fail "build_runtime_ui_ota.sh missing"
  grep -q 'STAGE/base' "$PACK" || fail "pack missing base stage"
  grep -q 'tip-vertical' "$PACK" || fail "pack missing tip-vertical stage"
  grep -q 'system-update-entry' "$PACK" || fail "pack missing system-update-entry wire"
  grep -q 'package-pins.json' "$PACK" || fail "pack missing package-pins.json"
  # runtime apply: tip-vertical-install after system-ui (need checks)
  TV="$AX/deploy/ota/tip-vertical-install.sh"
  grep -q 'agentos-system-update' "$TV" || fail "tip-vertical missing system-update"
  # only fail on path references (templates/bin), not retirement comments
  if grep -E 'settings-panel-system-ota/(templates|bin)' "$TV" 2>/dev/null; then
    fail "tip-vertical still points to retired settings-panel-system-ota paths"
  fi
  pass "OTA pack structural: base + tip-vertical + system-update-entry"
fi

# ── W3 ────────────────────────────────────────────────────────────────
if wave_match w3; then
  echo "=== W3 shell product pin + session matrix ==="
  DB="$AX/deploy/desktop-image/desktop-base"
  ENVF="$DB/agentos-shell-stack.env"
  grep -q 'product' "$ENVF" || fail "shell env missing product"
  grep -q 'AGENTOS_SHELL_STACK_MODE:-product' "$ENVF" || fail "default mode not product"
  grep -q '^agentos-mutter$' "$DB/package-set.list" || fail "package-set missing agentos-mutter"
  grep -q '^agentos-gnome-shell$' "$DB/package-set.list" || fail "package-set missing agentos-gnome-shell"
  grep -Eiq '^\s*gnome-shell\s*$' "$DB/package-set.list" && fail "Ubuntu gnome-shell still active in package-set" || pass "no Ubuntu gnome-shell in product list"
  grep -Eiq '^\s*mutter\s*$' "$DB/package-set.list" && fail "Ubuntu mutter still active" || pass "no Ubuntu mutter in product list"
  [ -f "$DB/SESSION_MATRIX.md" ] || fail "SESSION_MATRIX.md missing"
  PACK="$AX/vendor/agentos-shell-stack/scripts/pack-agentos-shell-stack.sh"
  grep -q 'versioned_provides' "$PACK" || fail "pack missing versioned_provides"
  DEB_DIR="${AGENTOS_SHELL_STACK_DEB_DIR:-/srv/agentnet-data/dev/debs/agentos-shell-stack}"
  GS=""
  if command -v dpkg-deb >/dev/null 2>&1; then
    GS=$(ls "$DEB_DIR"/agentos-gnome-shell_*+agentos.*.deb 2>/dev/null | sort -V | tail -1 || true)
  fi
  if [ -n "$GS" ] && command -v dpkg-deb >/dev/null 2>&1; then
    PROV=$(dpkg-deb -I "$GS" | grep -i Provides || true)
    echo "$PROV" | grep -q 'gnome-shell (=' || fail "deb Provides not versioned: $PROV"
    pass "versioned Provides on $(basename "$GS")"
  else
    grep -q 'versioned_provides' "$PACK" || fail "no versioned provides path"
    pass "versioned Provides logic present in pack (deb not on this host)"
  fi
  grep -q 'agentos-mutter' "$AX/deploy/ota/build_runtime_ui_ota.sh" || fail "OTA build missing shell pool stage"
  pass "OTA build stages shell-stack debs"
  bash -n "$PACK"
  # Install smoke: require evidence file from smoke-w3 (Yu host) or run offline apt-cache/dpkg check via helper
  SMOKE3="$SELF/smoke-w3-shell-install.sh"
  if [ -x "$SMOKE3" ]; then
    # Prefer evidence log from real Yu install (AGENTOS_W3_EVIDENCE_LOG); else live install.
    if bash "$SMOKE3"; then
      pass "W3 shell install smoke"
    else
      fail "W3 shell install smoke failed (set AGENTOS_W3_EVIDENCE_LOG or run live on Yu)"
    fi
  else
    fail "missing smoke-w3-shell-install.sh"
  fi
fi

# ── W4 ────────────────────────────────────────────────────────────────
if wave_match w4; then
  echo "=== W4 control-center dual-track / ota-apply ==="
  CC="$AX/vendor/agentos-control-center"
  [ -d "$CC/overlay" ] || fail "CC overlay missing"
  [ -f "$CC/scripts/build-l1-payload.sh" ] || fail "build-l1-payload missing"
  [ -f "$CC/scripts/fetch-upstream-46.0.1.sh" ] || fail "fetch-upstream missing"
  if grep -rn 'pkill' "$CC/overlay" 2>/dev/null | grep -viE 'NEVER|never|禁止|//|/\*|\*'; then
    fail "pkill found in overlay (not comment-only)"
  else
    pass "no pkill anti-pattern in overlay sources"
  fi
  # v2.2: OTA now goes via cc-agentos-panel (D-Bus) — refuse legacy shell-helper
  if grep -rq 'agentos-ota-apply' "$CC/overlay" 2>/dev/null; then
    fail "overlay still references legacy agentos-ota-apply shell helper (retired in v2.2)"
  else
    pass "no legacy agentos-ota-apply shell helper in overlay"
  fi
  [ -x "$AX/deploy/ota/control-center-install.sh" ] || fail "control-center-install not executable"
  grep -q 'agentos-control-center' "$AX/deploy/ota/control-center-install.sh" || fail "CC install path wrong"
  if grep -q '_recovery' "$CC/scripts/build-l1-payload.sh" 2>/dev/null; then
    fail "build-l1 reads _recovery"
  else
    pass "build does not use _recovery as source"
  fi
  bash -n "$AX/deploy/ota/control-center-install.sh"
  # v2.2: tip-only bake — control-center ships via tip-vertical + control-center-install, not apply-ota-package
  grep -q 'agentos-control-center\|control-center' "$AX/deploy/ota/control-center-install.sh" \
    || fail "control-center-install missing CC paths"
  [ -f "$AX/deploy/ota/system-update-entry/agentos-system-update.desktop" ] \
    || fail "system-update-entry desktop missing"
  pass "dual-track OTA: control-center-install + system-update-entry"
  SMOKE4="$SELF/smoke-w4-control-center-destdir.sh"
  if [ -x "$SMOKE4" ]; then
    if bash "$SMOKE4"; then
      pass "W4 control-center DESTDIR install smoke"
    else
      fail "W4 control-center DESTDIR smoke failed"
    fi
  else
    # smoke-w4 removed with legacy tar OTA in 6d40e88 — structural checks above suffice
    pass "W4 smoke-w4 optional (script retired with apply-ota-package)"
  fi
fi

# ── W5 ────────────────────────────────────────────────────────────────
if wave_match w5; then
  echo "=== W5 Sources + AGPK boundaries ==="
  IDX="$AX/deploy/SOURCES_AND_LAYER_INDEX.md"
  [ -f "$IDX" ] || fail "SOURCES_AND_LAYER_INDEX.md missing"
  grep -q 'AgentOS-Sources' "$IDX" || fail "index missing Sources path"
  # AGPK gate
  GATE_AGPK="$AX/deploy/gates/gate-agpk-preinstall-boundary.sh"
  [ -x "$GATE_AGPK" ] || fail "AGPK boundary gate missing"
  bash "$GATE_AGPK" || fail "AGPK gate failed"
  pass "AGPK/preinstall boundary gate"
fi

if [ "$FAIL" -ne 0 ]; then
  echo "GATE RESULT: FAIL"
  exit 1
fi
echo "GATE RESULT: PASS wave=$WAVE"
exit 0
