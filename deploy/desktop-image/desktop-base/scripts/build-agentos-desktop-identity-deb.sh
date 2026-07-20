#!/usr/bin/env bash
# Build agentos-desktop-identity.deb — brand/material rebrand package (no binary stack).
# Installs scripts + brand assets; postinst runs apply-material-rebrand.
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
DB="$(cd "$SELF/.." && pwd)"
OUT="${AGENTOS_IDENTITY_OUT:-/srv/agentnet-data/dev/debs/agentos-shell-stack}"
VER="${AGENTOS_IDENTITY_VER:-1.0.0+agentos.1}"
mkdir -p "$OUT"
PKG="$OUT/pkg-agentos-desktop-identity"
rm -rf "$PKG"
mkdir -p "$PKG/DEBIAN" \
  "$PKG/usr/share/agentos-x/desktop-base/src" \
  "$PKG/usr/share/doc/agentos-desktop-identity"

# ship full src tree needed for rebrand (scripts + brand + session + gdm)
rsync -a --delete \
  --exclude '.git' \
  "$DB/src/" "$PKG/usr/share/agentos-x/desktop-base/src/"

cat >"$PKG/DEBIAN/control" <<EOF
Package: agentos-desktop-identity
Version: $VER
Section: admin
Priority: optional
Architecture: all
Maintainer: AgentNet <dev@aiagentnet.cloud>
Depends: dconf-cli | dconf-gsettings-backend
Recommends: agentos-gnome-shell, agentos-mutter
Conflicts: ubuntu-desktop, ubuntu-desktop-minimal
Description: AgentOS desktop identity and material rebrand
 Replaces Ubuntu product identity on desktop (os-release, greeter logo,
 session entries, docs/app visibility). Technical base may remain Ubuntu-derived.
EOF

cat >"$PKG/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
S=/usr/share/agentos-x/desktop-base/src/scripts
if [ "$1" = configure ]; then
  if [ -x "$S/apply-material-rebrand.sh" ]; then
    bash "$S/apply-material-rebrand.sh" || true
  elif [ -x "$S/apply-login-brand.sh" ]; then
    bash "$S/apply-login-brand.sh" || true
  fi
fi
exit 0
EOF
chmod 755 "$PKG/DEBIAN/postinst"
chmod 755 "$PKG/usr/share/agentos-x/desktop-base/src/scripts/"*.sh 2>/dev/null || true

printf 'agentos-desktop-identity %s\n' "$VER" >"$PKG/usr/share/doc/agentos-desktop-identity/README"
dpkg-deb --build "$PKG" "$OUT/agentos-desktop-identity_${VER}_all.deb"
echo "built $OUT/agentos-desktop-identity_${VER}_all.deb"
ls -la "$OUT/agentos-desktop-identity_${VER}_all.deb"
