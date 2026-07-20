#!/usr/bin/env bash
# AgentOS · 材料包 / 依赖面 · 自主品牌化（os-release · session · docs · settings · wallpapers）
# 在 login-brand 之后执行。ROOTFS= 支持 bake chroot。
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
SRC="$(cd "$SELF/.." && pwd)"
ROOTFS="${ROOTFS:-}"
R() { if [ -n "$ROOTFS" ]; then echo "${ROOTFS}$1"; else echo "$1"; fi; }
run() {
  if [ -n "$ROOTFS" ] && [ -d "$ROOTFS" ]; then
    # shellcheck disable=SC2086
    chroot "$ROOTFS" "$@" 2>/dev/null || "$@"
  else
    "$@"
  fi
}

echo "=== apply-material-rebrand ==="

# ── 1) os-release / lsb · 产品身份（技术字段保留 ID_LIKE）────────────
mkdir -p "$(R /etc)" "$(R /usr/lib)" "$(R /etc/agentx)"
# backup once
for f in /etc/os-release /usr/lib/os-release; do
  d="$(R "$f")"
  if [ -f "$d" ] && [ ! -f "${d}.ubuntu-pre-agentos" ]; then
    cp -a "$d" "${d}.ubuntu-pre-agentos"
  fi
done

OS_CONTENT='PRETTY_NAME="AgentOS X"
NAME="AgentOS X"
VERSION_ID="1"
VERSION="AgentOS X"
VERSION_CODENAME=agentos
ID=agentos
ID_LIKE="ubuntu debian"
HOME_URL="https://www.aiagentnet.cloud"
SUPPORT_URL="https://www.aiagentnet.cloud"
BUG_REPORT_URL="https://www.aiagentnet.cloud"
PRIVACY_POLICY_URL="https://www.aiagentnet.cloud"
UBUNTU_CODENAME=noble
LOGO=agentos-logo
AGENTOS_EDITION=desktop
AGENTOS_BASE_MANUFACTURE=agentos-desktop-base
'
# /etc/os-release may be symlink to /usr/lib/os-release — write once via realpath
OS_ETC="$(R /etc/os-release)"
OS_LIB="$(R /usr/lib/os-release)"
if [ -L "$OS_ETC" ]; then
  # write target
  printf '%s\n' "$OS_CONTENT" >"$(readlink -f "$OS_ETC" 2>/dev/null || echo "$OS_LIB")"
elif [ -L "$OS_LIB" ] && [ "$(readlink -f "$OS_LIB" 2>/dev/null)" = "$(readlink -f "$OS_ETC" 2>/dev/null)" ]; then
  printf '%s\n' "$OS_CONTENT" >"$OS_ETC"
else
  printf '%s\n' "$OS_CONTENT" >"$OS_ETC"
  if [ -e "$OS_LIB" ] && [ ! "$OS_LIB" -ef "$OS_ETC" ]; then
    printf '%s\n' "$OS_CONTENT" >"$OS_LIB"
  fi
fi

cat >"$(R /etc/agentos-release)" <<'EOF'
NAME="AgentOS X"
PRETTY_NAME="AgentOS X Desktop"
ID=agentos
ID_LIKE=ubuntu debian
HOME_URL="https://www.aiagentnet.cloud"
AGENTOS_EDITION=desktop
AGENTOS_BASE_MANUFACTURE=agentos-desktop-base
EOF

# lsb-release if present
if [ -f "$(R /etc/lsb-release)" ]; then
  cat >"$(R /etc/lsb-release)" <<'EOF'
DISTRIB_ID=AgentOS
DISTRIB_RELEASE=1
DISTRIB_CODENAME=agentos
DISTRIB_DESCRIPTION="AgentOS X"
EOF
fi

# ── 2) Session 入口：隐藏 Ubuntu 会话，突出 agentos-x ───────────────
hide_desktop() {
  local f
  f="$(R "$1")"
  [ -f "$f" ] || return 0
  if ! grep -q '^NoDisplay=true' "$f" 2>/dev/null; then
    printf '\n# AgentOS: hide Ubuntu product session\nNoDisplay=true\nHidden=true\n' >>"$f"
  fi
  # rewrite Name if still Ubuntu product session
  sed -i \
    -e 's/^Name=Ubuntu$/Name=AgentOS X (legacy)/' \
    -e 's/^Name=Ubuntu on Wayland$/Name=AgentOS X (legacy Wayland)/' \
    -e 's/^Name=Ubuntu on Xorg$/Name=AgentOS X (legacy Xorg)/' \
    -e 's/^Name\[.*\]=Ubuntu.*/Name[en]=AgentOS X (legacy)/' \
    "$f" 2>/dev/null || true
}

for s in \
  /usr/share/wayland-sessions/ubuntu.desktop \
  /usr/share/wayland-sessions/ubuntu-wayland.desktop \
  /usr/share/xsessions/ubuntu.desktop \
  /usr/share/xsessions/ubuntu-xorg.desktop
do
  hide_desktop "$s"
done

# Ensure agentos-x session files exist (from overlay tree if available)
if [ -f "$SRC/session/agentos-x.desktop" ]; then
  mkdir -p "$(R /usr/share/wayland-sessions)" "$(R /usr/share/xsessions)" \
    "$(R /usr/share/gnome-session/sessions)"
  install -m 644 "$SRC/session/agentos-x.desktop" "$(R /usr/share/wayland-sessions/agentos-x.desktop)"
  install -m 644 "$SRC/session/agentos-x-xorg.desktop" "$(R /usr/share/xsessions/agentos-x.desktop)" 2>/dev/null \
    || install -m 644 "$SRC/session/agentos-x.desktop" "$(R /usr/share/xsessions/agentos-x.desktop)"
  [ -f "$SRC/session/agentos-x.session" ] && \
    install -m 644 "$SRC/session/agentos-x.session" "$(R /usr/share/gnome-session/sessions/agentos-x.session)"
fi

# Prefer agentos-x as default session for gdm + AccountsService
mkdir -p "$(R /etc/gdm3)" "$(R /var/lib/AccountsService/users)"
# Re-assert product gdm custom.conf keys (overlay may run before user exists)
if [ -f "$SRC/gdm/custom.conf" ]; then
  install -m 644 "$SRC/gdm/custom.conf" "$(R /etc/gdm3/custom.conf)"
elif [ -f "$(R /etc/gdm3/custom.conf)" ]; then
  # ensure autologin keys if conf already present
  grep -q '^AutomaticLoginEnable=true' "$(R /etc/gdm3/custom.conf)" 2>/dev/null \
    || printf '\n[daemon]\nAutomaticLoginEnable=true\nAutomaticLogin=agentx\nWaylandEnable=true\n' \
      >>"$(R /etc/gdm3/custom.conf)"
fi
# Pin session even if agentx user not yet created (AccountsService reads file by name)
if [ -f "$SRC/accountsservice/agentx" ]; then
  install -m 644 "$SRC/accountsservice/agentx" "$(R /var/lib/AccountsService/users/agentx)"
else
  cat >"$(R /var/lib/AccountsService/users/agentx)" <<'ASEOF'
[User]
Session=agentos-x
XSession=agentos-x
SystemAccount=false
ASEOF
fi

# ── 3) 材料包：Ubuntu 文档 / 报告 / 壁纸产品面 ───────────────────────
# Mask help that is Ubuntu Desktop Guide
for app in \
  /usr/share/applications/ubuntu-docs.desktop \
  /usr/share/applications/yelp.desktop \
  /usr/share/applications/ubuntu-welcome.desktop \
  /usr/share/applications/software-properties-gtk.desktop \
  /usr/share/applications/update-manager.desktop \
  /usr/share/applications/software-center.desktop \
  /usr/share/applications/org.gnome.Software.desktop \
  /usr/share/applications/snap-store_ubuntu-software.desktop \
  /usr/share/applications/ubuntu-system-settings.desktop
do
  f="$(R "$app")"
  if [ -f "$f" ]; then
    if ! grep -q '^NoDisplay=true' "$f" 2>/dev/null; then
      printf '\n# AgentOS: hide Ubuntu product app\nNoDisplay=true\nHidden=true\n' >>"$f"
    fi
  fi
done

# Wallpapers: solid AgentOS color as default gschema already; remove ubuntu default picture if forced
mkdir -p "$(R /usr/share/backgrounds/agentos)"
# 1x1 dark png optional skip — gschema primary-color is enough

# ── 4) ubuntu-settings 钩子：卸 update-notifier 产品 ────────────────
# gschema override already in desktop-base; strengthen here
mkdir -p "$(R /usr/share/glib-2.0/schemas)"
cat >"$(R /usr/share/glib-2.0/schemas/91_agentos-identity.gschema.override)" <<'EOF'
[org.gnome.desktop.background]
picture-options='none'
primary-color='#0C0B0A'
secondary-color='#0C0B0A'

[org.gnome.desktop.screensaver]
picture-options='none'
primary-color='#0C0B0A'

[org.gnome.desktop.interface]
gtk-theme='Yaru-dark'
icon-theme='Yaru'
color-scheme='prefer-dark'

[com.ubuntu.update-notifier]
no-show-notifications=true
show-apport-crashes=false
EOF

if [ -z "$ROOTFS" ]; then
  glib-compile-schemas /usr/share/glib-2.0/schemas 2>/dev/null || true
elif [ -x "$ROOTFS/usr/bin/glib-compile-schemas" ] || [ -x "$ROOTFS/bin/glib-compile-schemas" ]; then
  chroot "$ROOTFS" glib-compile-schemas /usr/share/glib-2.0/schemas 2>/dev/null || true
fi

# ── 5) 包元数据可见面：issue / issue.net ────────────────────────────
printf 'AgentOS X \\n \\l\n' >"$(R /etc/issue)"
printf 'AgentOS X\n' >"$(R /etc/issue.net)"

# ── 6) 登录品牌（依赖 apply-login-brand）────────────────────────────
if [ -f "$SELF/apply-login-brand.sh" ]; then
  export ROOTFS
  bash "$SELF/apply-login-brand.sh"
else
  echo "  WARN apply-login-brand.sh missing" >&2
fi

# ── 7) 证据 ─────────────────────────────────────────────────────────
{
  echo "material_rebrand=1"
  echo "os_release=agentos"
  echo "ubuntu_sessions=hidden"
  echo "applied_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
} >"$(R /etc/agentx/material-rebrand.version)"

echo "apply-material-rebrand: OK"
# print check
if [ -z "$ROOTFS" ]; then
  echo "  os-release ID=$(. /etc/os-release; echo "$ID")"
  echo "  PRETTY_NAME=$(. /etc/os-release; echo "$PRETTY_NAME")"
fi
