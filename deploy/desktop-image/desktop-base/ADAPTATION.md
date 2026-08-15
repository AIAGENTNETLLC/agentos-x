# AgentOS Desktop Base · 改造证据（含**源码树**）

| 字段 | 值 |
|------|-----|
| 组件 | `agentos-desktop-base` |
| 决策 | `DECISION_AgentOS_X_桌面底座自造与OTA穿透底座_2026-07-20.md` |
| 源码树 | `deploy/desktop-image/desktop-base/src/` |

## A. 源码级改造（本树真源 · 已合入）

| 上游对象 | 我方源码 | 落盘路径 | 手段 |
|----------|----------|----------|------|
| gnome-shell 默认主题 CSS | `src/gnome-shell/theme/AgentOS/gnome-shell.css` | `/usr/share/gnome-shell/theme/AgentOS/` | **自写主题源码**安装 |
| gdm greeter 配色/横幅 | `src/gdm/greeter.dconf-defaults` + `agentos-gdm.css` | `/etc/dconf/db/gdm.d/90-agentos-greeter` 等 | **自写 greeter 源** |
| gdm custom.conf | `src/gdm/custom.conf` | `/etc/gdm3/custom.conf` | **divert + 替换**（`WaylandEnable=false` greeter 亮屏） |
| greeter 亮屏种子 | `src/scripts/gdm-greeter-display-seed.sh` + `monitors-greeter.xml` + `Init-Default` + `systemd/gdm-10-agentos-display-seed.conf` | `/usr/lib/agentos-x/gdm-greeter-display-seed` · `/etc/gdm3/Init/Default` · gdm drop-in | **注销/冷 greeter 点亮已连接 DP** |
| gnome/ubuntu.session | `src/session/agentos-x.session` + `.desktop` | `gnome-session` / wayland-sessions | **自写会话源码** |
| 默认 gsettings | `src/schemas/90_agentos-desktop.gschema.override` | `/usr/share/glib-2.0/schemas/` | **自写 override 源码** + compile |

合入脚本：`src/scripts/apply-source-overlays.sh`（adapt 强制调用）。

## B. 装配 / 产品策略（非 GNOME C 源码）

| # | 改造 | 实现 |
|---|------|------|
| 1 | **不装** `ubuntu-desktop-minimal` 元包 | `package-set.list` |
| 2 | 去 Ubuntu 系统更新用户面 | `agentos-disable-ubuntu-update-surface.sh` |
| 3 | 产品 os-release | `/etc/agentos-release` + `AGENTOS_*` |
| 4 | OTA 穿透 | `base-apply` + base-security pins |

## C. Shell 栈自建（kent 2026-07-20 钉死 · 长期）

| 项 | 状态 |
|----|------|
| 决策 | **长期不跟** Ubuntu `mutter`/`gnome-shell` deb；产品包 **`agentos-mutter` / `agentos-gnome-shell`** |
| 仓 | `vendor/agentos-mutter` · `vendor/agentos-gnome-shell`（骨架+debian 模板） |
| 首包 deb 编出 | **pending bootstrap on the build host** |
| package-set | 过渡仍列 noble `mutter`/`gnome-shell` 并标 **BOOTSTRAP_ONLY** |
| gdm greeter gresource 重打包 | 未做（dconf+CSS 源已有） |

真源：`delivery/DECISION_AgentOS_X_自建mutter与gnome-shell包_2026-07-20.md`  
Spec：`delivery/SPEC_AgentOS_X_agentos-mutter与gnome-shell自建包_2026-07-20.md`

## 禁止

- 宣称「已自建 agentos-mutter/shell」而只有 apt 装 Ubuntu 包  
- 装完不跑 `apply-source-overlays`  
- OTA 空 base 冒充穿透  
- 长期跟 Ubuntu deb 当产品 shell 更新  
