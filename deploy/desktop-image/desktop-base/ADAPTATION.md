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
| gdm custom.conf | `src/gdm/custom.conf` | `/etc/gdm3/custom.conf` | **divert + 替换** |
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

## C. 诚实边界（本迭代仍未做）

| 项 | 状态 |
|----|------|
| mutter / gnome-shell **C 源码** fork 全量 meson 重编 | **未做**（仍用 noble 二进制） |
| gdm greeter **gresource 重打包** 内嵌 CSS | **未做**（CSS 源已落盘，dconf greeter 已生效） |
| 全量替换 libgnome 等 | **未做** |

下步若 kent 指定：对 gnome-shell / gdm 做 **debian 源码包 patch + 重编**（宇数据盘），本树 `src/patches/` 扩 unified diff。

## 禁止

- 宣称「已改 GNOME 全栈 C 源码」而只有 apt 清单  
- 装完不跑 `apply-source-overlays`  
- OTA 空 base 冒充穿透  
