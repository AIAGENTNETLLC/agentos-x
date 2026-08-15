# Shell stack 运行时依赖真源（持久化 · 禁烤盘现凑）

> 事故 2026-07-20：fat deb Depends 过瘦 → 装盘后 gnome-shell `ldd` 缺库。  
> **真源在 git**，不是live build host `apt install`、不是聊天补丁。

## 必须同步的四处

| 位置 | 作用 |
|------|------|
| `deploy/desktop-image/desktop-base/package-set.list` | bake 显式 apt 装进 rootfs |
| `deploy/desktop-image/desktop-base/install-agentos-desktop-base.sh` | dpkg shell 前 pre-install + ldd 闸 |
| `vendor/agentos-shell-stack/scripts/pack-agentos-shell-stack.sh` | 全量重编 fat deb 的 Depends |
| `vendor/agentos-shell-stack/scripts/repack-shell-depends-only.sh` | 只改 Depends 重打 deb |
| `vendor/agentos-gnome-shell/debian/control` | 模板/文档级 Depends |

改一处依赖 → **四处一起改**，再 `AGENTOS_SHELL_STACK_REV++` 出新 deb。

## 关键运行时包（Desktop shell 硬依赖）

```
libeis1 libei1 libdisplay-info1 libinput10
libstartup-notification0 libxcb-res0
libxkbfile1 libxkbcommon0 libxkbcommon-x11-0
libice6 libsm6 libxt6
gir1.2-adw-1 gir1.2-gtk-4.0 …（见 package-set.list shell 段）
```

## Build-host artifacts

```
$AGENTOS_DATA/debs/agentos-shell-stack/agentos-*-*+agentos.N_*.deb
```

烤盘 `sort -V | tail -1` 取最新 N；**禁止**手装到客户盘当交付。
