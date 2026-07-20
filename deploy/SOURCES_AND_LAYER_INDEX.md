# AgentOS X · Sources + 系统分层路径索引（L6 / W5）

| 角色 | 本机优先路径 | 宇路径 | 权威远端 |
|------|--------------|--------|----------|
| **Desktop UI 元库** | `/Users/kentlee/project/AgentOS X/AgentOS-Sources` | `/srv/agentnet-data/src/AgentOS-Sources` | GitHub `AIAGENTNETLLC/AgentOS-Sources` (private) |
| **agentos-x 产品仓** | `/Users/kentlee/project/AgentOS X/agentos-x` | `/srv/agentnet-data/src/agentos-x` | Forgejo `agentnet/agentos-x` |
| **monorepo 治理** | `/Users/kentlee/project` | `/srv/agentnet-data/src/project` | `edelmankentlee-tech/project` |
| **AGPK 市场** | `/Users/kentlee/github-company/AGPK-MARKET` | `…/src/github-company/AGPK-MARKET` | GitHub `AIAGENTNETLLC/AGPK-MARKET` |

## agentos-x deploy 接线

| 层 | 路径 |
|----|------|
| L0 desktop-base | `deploy/desktop-image/desktop-base/` |
| L0 server-base | `deploy/server-image/server-base/` |
| L1 base-security | `deploy/base-security/` |
| L2 shell-stack | `vendor/agentos-shell-stack/` · `vendor/agentos-mutter/` · `vendor/agentos-gnome-shell/` |
| L4 control-center | `vendor/agentos-control-center/` · `deploy/ota/control-center-install.sh` |
| OTA 一体 | `deploy/ota/build_runtime_ui_ota.sh` · `base-apply.sh` · `system-ui-install.sh` |
| Gates | `deploy/gates/gate-w1-w5-system-layers.sh` · `gate-agpk-preinstall-boundary.sh` |

## Sources ↔ bake/OTA

- `build_runtime_ui_ota.sh` 解析 `AGENTOS_SOURCES`（优先 monorepo `AgentOS X/AgentOS-Sources`）。
- system-ui install 从 OTA 包内 `system-ui/AgentOS-Sources` 执行。
- control-center **binary** 不在 Sources 时：必须在 OTA `control-center/` payload；LEDGER 写明是否含 ELF。

## 版本映射

**真源表：** `deploy/VERSION_MAP.md`（替换波次必填 LEDGER 字段）。

| 系统 X.Y.Z (kent 批) | agentos-x SHA | Sources SHA | shell +agentos.N | CC payload |
|---------------------|---------------|-------------|------------------|------------|
| _pending_ | `git rev-parse` | `git rev-parse` Sources | 3+ (Yu debs) | L1 payload path |

## 替换波次接线

| 动作 | 脚本 |
|------|------|
| bake 桌面 | `desktop-base/install-agentos-desktop-base.sh` (product) |
| OTA 装 shell | `ota/apply-shell-stack-from-pool.sh` ← `base-apply` |
| OTA 打 shell deb | `build_runtime_ui_ota.sh` REQUIRE_SHELL_POOL=1 |
| CC | `control-center-install.sh` + payload auto-discover |
| 门禁 | `gates/gate-replace-wave.sh` |

*替换波次 · 禁止擅自换路径 · CDN 须 kent 批号*
