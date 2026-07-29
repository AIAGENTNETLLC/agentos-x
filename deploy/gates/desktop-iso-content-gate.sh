#!/usr/bin/env bash
# AgentOS Desktop ISO content gate — tip + FULL bins + (optional) residual rootfs + ISO squash.
# FAIL_COUNT>0 → GATE_VERDICT=FAIL_NO_REBAKE (must not claim bake ready).
#
# Usage (Yu):
#   source /etc/profile.d/agentnet-dev.sh
#   bash deploy/gates/desktop-iso-content-gate.sh
# Env:
#   AX_ROOT  agentos-x tip (default /srv/agentnet-data/src/agentos-x)
#   FULL_DIR bake FULL binaries (default /srv/agentnet-data/dev/target/full)
#   ROOTFS   residual work rootfs (default …/iso-bake/work/desktop/rootfs) — informational if stale
#   ISO_PATH optional finished ISO for squash probe
set -euo pipefail
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

AX_ROOT="${AX_ROOT:-/srv/agentnet-data/src/agentos-x}"
FULL_DIR="${FULL_DIR:-/srv/agentnet-data/dev/target/full}"
ROOTFS="${ROOTFS:-/srv/agentnet-data/iso-bake/work/desktop/rootfs}"
ISO_PATH="${ISO_PATH:-/srv/agentnet-data/iso-bake/out/agentos-x-desktop-x.0.3-test.iso}"
LOG_DIR="${LOG_DIR:-/srv/agentnet-data/iso-bake/logs}"
mkdir -p "$LOG_DIR"
REPORT="${REPORT:-$LOG_DIR/iso-desktop-gate-$(date -u +%Y%m%dT%H%M%SZ).txt}"
FAIL=0
: >"$REPORT"

pass() { echo "PASS  $*" | tee -a "$REPORT"; }
fail() { echo "FAIL  $*" | tee -a "$REPORT"; FAIL=$((FAIL + 1)); }
warn() { echo "WARN  $*" | tee -a "$REPORT"; }
info() { echo "INFO  $*" | tee -a "$REPORT"; }

{
  echo "=== AgentOS Desktop ISO content gate ==="
  echo "ts=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "AX_ROOT=$AX_ROOT"
  if [ -d "$AX_ROOT/.git" ]; then
    echo "tip=$(git -C "$AX_ROOT" rev-parse HEAD 2>/dev/null || true)"
    echo "tip_subj=$(git -C "$AX_ROOT" log -1 --oneline 2>/dev/null || true)"
  fi
  echo
} | tee -a "$REPORT"

# ── A tip source ───────────────────────────────────────────────────────────
echo "### A tip source" | tee -a "$REPORT"
LAUNCH="$AX_ROOT/deploy/desktop-image/settings-launcher/agentos-settings"
if [ -f "$LAUNCH" ]; then
  pass "A1-settings-launcher-present"
  if grep -qE '^set -e' "$LAUNCH"; then
    fail "A1-settings-set-e" "canonical launcher must not use set -e"
  else
    pass "A1-settings-no-set-e"
  fi
  # 2026-07-30: product path = native agentos-settings only (no Ubuntu CC remodel)
  if grep -q 'gnome-control-center-stock' "$LAUNCH" \
    || grep -qE '_run_stock|_run_fork|_FORK_BIN|_STOCK_BIN' "$LAUNCH"; then
    fail "A1-native-only" "launcher still has stock/fork CC product path"
  else
    pass "A1-native-only"
  fi
  if grep -q 'not falling back to GNOME Control Center' "$LAUNCH" \
    && grep -q '/usr/local/lib/agentos-x/agentos-settings' "$LAUNCH"; then
    pass "A1-native-libexec-path"
  else
    fail "A1-native-libexec-path" "missing native binary path or honest no-CC message"
  fi
  if awk '
    /^[[:space:]]*#/ {next}
    /^[[:space:]]*$/ {next}
    /^[a-zA-Z_][a-zA-Z0-9_]*\(\)/ {in_fn=1}
    /^}/ {in_fn=0}
    !in_fn && /^export XDG_DATA_DIRS=.*agentos-control-center/ { bad=1 }
    END { exit bad ? 0 : 1 }
  ' "$LAUNCH"; then
    fail "A1-no-global-fork-xdg" "global export XDG_DATA_DIRS fork share still present"
  else
    pass "A1-no-global-fork-xdg"
  fi
  # mode: install script forces 755; source should be executable too
  if [ -x "$LAUNCH" ]; then
    pass "A1-launcher-executable"
  else
    fail "A1-launcher-executable" "chmod +x settings-launcher/* in tip"
  fi
else
  fail "A1-settings-launcher-missing" "$LAUNCH"
fi

BAKE="$AX_ROOT/deploy/desktop-image/build-desktop-iso.sh"
if grep -q 'enable agentx-api.service' "$BAKE" && ! grep -qE 'systemctl disable agentx-api\.service' "$BAKE"; then
  pass "A2-enable-agentx-api"
else
  fail "A2-enable-agentx-api" "bake must enable agentx-api (not disable)"
fi
if grep -A8 'REQUIRED_MULTI_USER' "$AX_ROOT/deploy/desktop-image/assert-desktop-systemd-enable.sh" | grep -q agentx-api; then
  pass "A2-assert-agentx-api-required"
else
  fail "A2-assert-agentx-api-required" "assert missing agentx-api"
fi
grep -q 'install-settings-launcher.sh' "$BAKE" && pass "A3-settings-launcher-wired" || fail "A3-settings-launcher-wired" "not wired"
# recovery: must land under iso/agentos/ and rm live residual (not require zero mentions of live/recovery)
if grep -q 'iso/agentos/recovery.squashfs' "$BAKE" && grep -q 'rm -f .*iso/live/recovery.squashfs' "$BAKE"; then
  pass "A4-recovery-agentos-not-live"
else
  fail "A4-recovery-agentos-not-live" "must write iso/agentos/recovery and purge live/recovery"
fi
# OTA tar: ban live call; comments OK
if grep -E '^\s*(sudo\s+)?(bash\s+)?[^\s#]*apply-ota-package' "$BAKE" >/dev/null 2>&1; then
  fail "A5-no-ota-tar" "bake must not invoke apply-ota-package"
else
  pass "A5-no-ota-tar-reapply"
fi
if grep -q '\[6e-final\]\|setuid assert immediately before mksquashfs' "$BAKE"; then
  pass "A6-setuid-before-squash"
else
  fail "A6-setuid-before-squash" "need final setuid assert immediately before mksquashfs"
fi

# ── B FULL binaries ────────────────────────────────────────────────────────
echo | tee -a "$REPORT"
echo "### B FULL host binaries" | tee -a "$REPORT"
need_elf() {
  local p="$1" min="$2" name="$3"
  if [ ! -x "$p" ]; then
    fail "B-$name" "missing $p"
    return
  fi
  local sz
  sz=$(stat -c%s "$p")
  if command -v file >/dev/null 2>&1; then
    if ! file -b "$p" | grep -qi ELF; then
      fail "B-$name-elf" "not ELF: $(file -b "$p")"
      return
    fi
  fi
  if [ "$sz" -lt "$min" ]; then
    fail "B-$name-size" "size=$sz min=$min"
  else
    pass "B-$name ($sz)"
  fi
}
need_elf "$FULL_DIR/agentx" 30000000 agentx
if [ -x "$FULL_DIR/agentx" ]; then
  if "$FULL_DIR/agentx" upgrade --help 2>&1 | grep -q -- '--package' \
    && "$FULL_DIR/agentx" upgrade --help 2>&1 | grep -q -- '--ota-manifest'; then
    pass "B-agentx-package-cli"
  else
    fail "B-agentx-package-cli" "missing --package/--ota-manifest"
  fi
fi
need_elf "$FULL_DIR/agentx-api" 10000000 agentx-api
need_elf "$FULL_DIR/agentnet-im-app" 15000000 im-app
if [ -x "$FULL_DIR/agentnet-im-app" ] \
  && (grep -aao 'operator_session_token' "$FULL_DIR/agentnet-im-app" 2>/dev/null | head -1 | grep -q .); then
  pass "B-im-operator-session-token"
else
  fail "B-im-operator-session-token" "binary lacks operator_session_token string"
fi
# CC fork binary optional (diagnostics only); native settings is product path
if [ -x "$FULL_DIR/agentos-control-center" ]; then
  need_elf "$FULL_DIR/agentos-control-center" 1000000 cc
else
  warn "B-cc" "agentos-control-center FULL optional (native settings is product path)"
fi
need_elf "$FULL_DIR/office-suite-api" 1000000 office-api
# Native settings ELF required for ship product path
if [ -x "$FULL_DIR/agentos-settings" ]; then
  need_elf "$FULL_DIR/agentos-settings" 500000 agentos-settings
else
  fail "B-agentos-settings-elf" "FULL_DIR missing agentos-settings — cargo build -p agentos-settings --release"
fi
if find /opt/agentos-control-center "$FULL_DIR" -name '*display*.so' 2>/dev/null | head -1 | grep -q .; then
  pass "B-cc-panels-present"
else
  warn "B-cc-panels" "no CC panel .so — OK when product Settings is native agentos-settings"
fi

# ── C ISO squash (truth of last ship) ─────────────────────────────────────
echo | tee -a "$REPORT"
echo "### C finished ISO squash (if present)" | tee -a "$REPORT"
SQ=""
if [ -f "${ISO_PATH%/*}/../work/desktop/iso/live/filesystem.squashfs" ]; then
  SQ="${ISO_PATH%/*}/../work/desktop/iso/live/filesystem.squashfs"
fi
# normalize
for cand in \
  /srv/agentnet-data/iso-bake/work/desktop/iso/live/filesystem.squashfs \
  "$SQ"
do
  [ -f "$cand" ] && SQ="$cand" && break
done
if [ -n "$SQ" ] && [ -f "$SQ" ]; then
  info "squash=$SQ"
  MNT=$(mktemp -d /tmp/iso-gate-sq-XXXXXX)
  if mount -o loop,ro "$SQ" "$MNT" 2>/dev/null; then
    mode=$(stat -c%a "$MNT/usr/bin/sudo" 2>/dev/null || echo 0)
    own=$(stat -c%U:%G "$MNT/usr/bin/sudo" 2>/dev/null || echo ?)
    if [ "$mode" = "4755" ] && [ "$own" = "root:root" ]; then
      pass "C-squash-sudo-setuid ($mode $own)"
    else
      fail "C-squash-sudo-setuid" "mode=$mode own=$own need 4755 root:root"
    fi
    [ -x "$MNT/usr/local/bin/agentx-api" ] && pass "C-squash-agentx-api-bin" || fail "C-squash-agentx-api-bin" "missing"
    if [ -x "$MNT/usr/local/bin/agentos-settings" ]; then
      pass "C-squash-settings"
      # 2026-07-30: baked product path = native-only (not stock/fork CC)
      if grep -qE 'gnome-control-center-stock|_run_stock|_run_fork' \
        "$MNT/usr/local/bin/agentos-settings"; then
        fail "C-squash-settings-native-only" "baked launcher still has stock/fork CC path"
      elif grep -q 'not falling back to GNOME Control Center' \
        "$MNT/usr/local/bin/agentos-settings"; then
        pass "C-squash-settings-native-only"
      else
        fail "C-squash-settings-native-only" "baked launcher missing native-only marker"
      fi
      if [ -x "$MNT/usr/local/lib/agentos-x/agentos-settings" ]; then
        pass "C-squash-settings-native-elf"
      else
        fail "C-squash-settings-native-elf" "missing /usr/local/lib/agentos-x/agentos-settings"
      fi
      if awk '
        /^[[:space:]]*#/ {next}
        /^[[:space:]]*$/ {next}
        /^[a-zA-Z_][a-zA-Z0-9_]*\(\)/ {in_fn=1}
        /^}/ {in_fn=0}
        !in_fn && /^export XDG_DATA_DIRS=.*agentos-control-center/ { bad=1 }
        END { exit bad ? 0 : 1 }
      ' "$MNT/usr/local/bin/agentos-settings"; then
        fail "C-squash-settings-no-global-fork-xdg" "baked launcher still global-exports fork share"
      else
        pass "C-squash-settings-no-global-fork-xdg"
      fi
    else
      fail "C-squash-settings" "missing"
    fi
    umount "$MNT" || true
  else
    warn "C-squash-mount" "cannot mount $SQ"
  fi
  rmdir "$MNT" 2>/dev/null || true
else
  warn "C-squash" "no filesystem.squashfs — skip ISO content probe"
fi

# ── D residual rootfs (stale ok to FAIL — must not claim ship) ─────────────
echo | tee -a "$REPORT"
echo "### D residual work/rootfs (stale after tip fix = expected FAIL until bake)" | tee -a "$REPORT"
if [ -d "$ROOTFS" ]; then
  if [ -L "$ROOTFS/etc/systemd/system/multi-user.target.wants/agentx-api.service" ]; then
    pass "D-rootfs-api-enabled"
  else
    fail "D-rootfs-api-enabled" "stale rootfs: agentx-api not enabled (tip fixed)"
  fi
  if [ -f "$ROOTFS/usr/local/bin/agentos-settings" ]; then
    if grep -qE '^set -e' "$ROOTFS/usr/local/bin/agentos-settings"; then
      fail "D-rootfs-settings-set-e" "stale launcher set -e"
    else
      pass "D-rootfs-settings-no-set-e"
    fi
    # 2026-07-30: residual must be native-only (stale stock launcher = FAIL until rebake)
    if grep -qE 'gnome-control-center-stock|_run_stock|_run_fork|_ensure_gnome_desktop' \
      "$ROOTFS/usr/local/bin/agentos-settings"; then
      fail "D-rootfs-settings-native-only" "stale rootfs still has CC stock/fork/GNOME force path"
    elif grep -q 'not falling back to GNOME Control Center' \
      "$ROOTFS/usr/local/bin/agentos-settings"; then
      pass "D-rootfs-settings-native-only"
    else
      fail "D-rootfs-settings-native-only" "stale launcher not native product path"
    fi
    if [ -x "$ROOTFS/usr/local/lib/agentos-x/agentos-settings" ]; then
      pass "D-rootfs-settings-native-elf"
    else
      fail "D-rootfs-settings-native-elf" "stale rootfs missing native settings ELF"
    fi
  fi
  im_r=$(stat -c%s "$ROOTFS/usr/bin/agentnet-im-app" 2>/dev/null || echo 0)
  im_f=$(stat -c%s "$FULL_DIR/agentnet-im-app" 2>/dev/null || echo 0)
  info "D-im rootfs=$im_r full=$im_f"
  if [ "$im_r" = "$im_f" ] && [ "$im_r" != "0" ]; then
    pass "D-im-matches-full"
  else
    fail "D-im-stale" "rootfs IM != FULL tip binary"
  fi
  # residual sudo: if poisoned, warn (not tip bug if squash PASS)
  if [ -f "$ROOTFS/usr/bin/sudo" ]; then
    rm_mode=$(stat -c%a "$ROOTFS/usr/bin/sudo")
    rm_own=$(stat -c%U:%G "$ROOTFS/usr/bin/sudo")
    if [ "$rm_mode" = "4755" ] && [ "$rm_own" = "root:root" ]; then
      pass "D-rootfs-sudo-ok"
    else
      warn "D-rootfs-sudo-poisoned" "mode=$rm_mode own=$rm_own (residual only; check C-squash)"
    fi
  fi
else
  warn "D-rootfs" "no residual rootfs"
fi

# ── E Sources UI ───────────────────────────────────────────────────────────
echo | tee -a "$REPORT"
echo "### E Sources UI" | tee -a "$REPORT"
SRC="$AX_ROOT/AgentOS-Sources"
[ -f "$SRC/install-all-ui.sh" ] || [ -f "$SRC/scripts/install-all-ui.sh" ] && pass "E-install-all-ui" || fail "E-install-all-ui" "missing"
for c in settings-shell agentx-llm-config shell-chrome-gnome icon-kit; do
  [ -d "$SRC/components/ui/$c" ] && pass "E-ui-$c" || fail "E-ui-$c" "missing"
done
[ -f "$SRC/components/ui/settings-shell/launcher/agentos-settings" ] && pass "E-settings-shell-launcher" || fail "E-settings-shell-launcher" "missing"

# ── Verdict ────────────────────────────────────────────────────────────────
# Tip readiness = A+B+E only. Residual D fails do not block "tip ready" if listed as STALE.
# Rebake allowed only when A+B+E all pass AND user approves ISO_VER.
TIP_FAIL=0
while IFS= read -r line; do
  case "$line" in
    FAIL\ \ A*|FAIL\ \ B*|FAIL\ \ E*) TIP_FAIL=$((TIP_FAIL + 1)) ;;
  esac
done <"$REPORT"

echo | tee -a "$REPORT"
echo "### VERDICT" | tee -a "$REPORT"
echo "FAIL_COUNT=$FAIL" | tee -a "$REPORT"
echo "TIP_SOURCE_FAIL_COUNT=$TIP_FAIL" | tee -a "$REPORT"
if [ "$TIP_FAIL" -eq 0 ]; then
  echo "TIP_GATE=PASS (source+FULL ready; residual rootfs may still be stale)" | tee -a "$REPORT"
else
  echo "TIP_GATE=FAIL_NO_REBAKE (fix tip source first)" | tee -a "$REPORT"
fi
if [ "$FAIL" -eq 0 ]; then
  echo "GATE_VERDICT=ALL_PASS" | tee -a "$REPORT"
else
  echo "GATE_VERDICT=HAS_FAIL (see TIP_GATE; do not ship residual D fails as PASS)" | tee -a "$REPORT"
fi
echo "REPORT=$REPORT" | tee -a "$REPORT"
exit 0
