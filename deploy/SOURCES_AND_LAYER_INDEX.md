# AgentOS X · Sources + 系统分层路径索引

| 角色 | 本机优先路径 | 宇路径 | 权威远端 |
|------|--------------|--------|----------|
| **agentos-x（含 UI 元库）** | `/Users/kentlee/project/AgentOS X/agentos-x` | `/srv/agentnet-data/src/agentos-x` | Forgejo `agentnet/agentos-x` |
| **Desktop UI 元库（in-tree）** | `…/agentos-x/AgentOS-Sources` | `…/agentos-x/AgentOS-Sources` | **同** agentos-x tip（**无独立仓**） |
| **兼容 symlink** | `AgentOS X/AgentOS-Sources` → `agentos-x/AgentOS-Sources` | `src/AgentOS-Sources` → `src/agentos-x/AgentOS-Sources`（可选） | — |
| **monorepo 治理** | `/Users/kentlee/project` | `/srv/agentnet-data/src/project` | Forgejo `agentnet/project` |
| **AGPK 市场** | `/Users/kentlee/github-company/AGPK-MARKET` | `…/src/github-company/AGPK-MARKET` | GitHub `AIAGENTNETLLC/AGPK-MARKET` |

> **2026-07-21：** Sources **不再**独立 git / 独立 Forgejo tip；目录挂在 agentos-x 仓内。  
> 真源：`delivery/DECISION_AgentOS_Sources本机路径_OTA打UI_2026-07-19.md` · `DECISION_Git托管_…`。

## agentos-x deploy 接线

| 层 | 路径 |
|----|------|
| L0 desktop-base | `deploy/desktop-image/desktop-base/` |
| L0 server-base | `deploy/server-image/server-base/` |
| L1 base-security | `deploy/base-security/` |
| L2 shell-stack | `vendor/agentos-shell-stack/` · `vendor/agentos-mutter/` · `vendor/agentos-gnome-shell/` |
| L4 control-center | `vendor/agentos-control-center/` · `deploy/ota/control-center-install.sh` |
| OTA 一体 | `deploy/ota/build_runtime_ui_ota.sh` · `base-apply.sh` · `system-ui-install.sh` |
| Gates | `deploy/gates/preflight-desktop-iso-bake.sh`（P5 = in-tree Sources + agentos-x tip） |

## Sources ↔ bake/OTA

- `build_runtime_ui_ota.sh` 解析 `AGENTOS_SOURCES`（优先 `agentos-x/AgentOS-Sources`）。
- system-ui install 从 OTA 包内 `system-ui/AgentOS-Sources` 执行。
- preflight P5：对账 **agentos-x ↔ Forgejo agentos-x tip**（含 Sources 树 clean），**禁止**再对账独立 Sources remote。
- control-center **binary** 不在 Sources 时：必须在 OTA `control-center/` payload；LEDGER 写明是否含 ELF。

## 版本映射

**真源表：** `deploy/VERSION_MAP.md`。

| 系统 X.Y.Z (kent 批) | agentos-x SHA（**已含 Sources**） | shell +agentos.N | CC payload |
|---------------------|-----------------------------------|------------------|------------|
| _pending_ | `git rev-parse` agentos-x | 3+ (Yu debs) | L1 payload path |

**禁止**再单列独立 Sources 仓 SHA。
