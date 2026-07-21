# AgentOS X · 版本映射（P2 元库 / 替换波次）

| 字段 | 当前值 | 备注 |
|------|--------|------|
| **系统 X.Y.Z（对外）** | _待 kent 批准_ | 禁止 agent 自拟 latest |
| **agentos-x SHA** | 见 `git rev-parse HEAD` | Forgejo `agentnet/agentos-x`（**含 in-tree Sources**） |
| **AgentOS-Sources** | **并入 agentos-x**（2026-07-21） | **无独立 SHA**；与 agentos-x tip 同一 commit |
| **shell +agentos.N** | 3（或 Yu 最新 deb） | fat deb · versioned Provides |
| **CC payload** | L1 overlay + DESTDIR 可复现；Yu meson 路径 | `/opt/agentos-control-center` |
| **agentx-runtime CDN** | **0.0.1**（2026-07-21 重基线） | 自 **ISO x.1.0** 起算；旧 1.3.x 已从 CDN 删除；见 `AgentOS-Sources/docs/OTA_PACK_LEDGER.md` |

## 路径真源

| 角色 | 路径 |
|------|------|
| agentos-x（**含 Sources**） | `AgentOS X/agentos-x` · 宇 `/srv/agentnet-data/src/agentos-x` |
| Sources 目录 | **`agentos-x/AgentOS-Sources/`**（同仓）；兼容 symlink `AgentOS X/AgentOS-Sources` → `agentos-x/AgentOS-Sources` |
| shell debs | `/srv/agentnet-data/dev/debs/agentos-shell-stack/` |
| CC payload | `/srv/agentnet-data/ws/agentos-cc-build/control-center-L1-payload.tar.gz` |

## 生成命令

```bash
# 本机
echo "agentos-x=$(git -C 'AgentOS X/agentos-x' rev-parse --short HEAD)"
echo "sources=in-tree@agentos-x-$(git -C 'AgentOS X/agentos-x' rev-parse --short HEAD)"
# 宇 shell debs
ls /srv/agentnet-data/dev/debs/agentos-shell-stack/*agentos*.deb
```

## LEDGER 发版必填

每次公开 OTA：系统版 · **agentos-x SHA（已含 Sources）** · shell deb 文件名 · CC payload sha256 · 是否含 base pool。  
**禁止**再单列独立 Sources 仓 SHA。
