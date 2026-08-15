# agentos-gnome-shell

**AgentOS 自建桌面 Shell 包**（长期 **不** 跟 Ubuntu `gnome-shell` deb 作产品真源）。

| 字段 | 值 |
|------|-----|
| 决策 | monorepo `delivery/DECISION_AgentOS_X_自建mutter与gnome-shell包_2026-07-20.md` |
| 包名 | `agentos-gnome-shell` |
| 依赖 | **`agentos-mutter`**（产品态） |
| 上游原材料 | GNOME gnome-shell（noble 对齐 major） |
| 编译 | **Linux build-host data disk only** |

## 状态

| 阶段 | 状态 |
|------|------|
| 仓骨架 / debian 模板 | **本提交** |
| 上游源码 / 首包 deb | **pending bootstrap on the build host**（先于或紧跟 agentos-mutter） |
| 与 desktop-base/src 主题会话 | 会话/CSS 叠在本包之上，不替代本包 |

## 禁止

- `apt install gnome-shell` 冒充已交付  
- 依赖 Ubuntu `mutter` 而不用 `agentos-mutter`（产品态）  
