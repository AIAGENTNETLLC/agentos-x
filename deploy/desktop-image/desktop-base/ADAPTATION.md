# AgentOS Desktop Base · 改造证据（非原装 Ubuntu 桌面）

| 字段 | 值 |
|------|-----|
| 组件 | `agentos-desktop-base` |
| 决策 | `DECISION_AgentOS_X_桌面底座自造与OTA穿透底座_2026-07-20.md` |
| 规则 | **可改上游代码/包；禁止原封不动复用 ubuntu-desktop-minimal 元包当产品桌面** |

## 相对上游做了什么

| # | 改造 | 实现 |
|---|------|------|
| 1 | **不装** `ubuntu-desktop-minimal` / `ubuntu-desktop` 元包 | `package-set.list` 显式清单 |
| 2 | 去掉 Ubuntu 系统更新用户面 | `adapt` → `agentos-disable-ubuntu-update-surface.sh` + mask timers |
| 3 | 产品 os-release / 身份戳 | `/etc/agentos-release` + `os-release` 追加 `AGENTOS_*` |
| 4 | 禁止 Software/Updater 当系统更新 | desktop 覆盖 + Hidden |
| 5 | 改造清单落盘可审计 | `/etc/agentx/desktop-base.manifest` + 本文件拷贝 |
| 6 | OTA 再 apply 同套改造 | 包内 `desktop-base/adapt-*.sh` 与 bake 同源 |

## 原材料说明

- debootstrap + **显式 deb 包名** 来自 noble 池（技术原材料）。  
- **产品桌面底座** = 包清单选择权 + 本 ADAPTATION 改造管线，不是上游元包任务名。  
- GNOME/gdm 等仍可 pin 上游 binary **经改造管线后**交付；后续组件可升为 fork 重编（control-center 已 L1 fork 另轨）。

## 禁止

- bake 默认 `apt install ubuntu-desktop-minimal`  
- 装完不跑 adapt 就宣称 AgentOS Desktop  
- OTA 空 `base/package-pins` 冒充底座穿透  
