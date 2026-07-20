# AgentOS X · 版本映射（P2 元库 / 替换波次）

| 字段 | 当前值 | 备注 |
|------|--------|------|
| **系统 X.Y.Z（对外）** | _待 kent 批准_ | 禁止 agent 自拟 latest |
| **agentos-x SHA** | 见 `git rev-parse HEAD` | Forgejo `agentnet/agentos-x` |
| **AgentOS-Sources SHA** | 见下表生成 | 公司仓 / monorepo clone |
| **shell +agentos.N** | 3（或 Yu 最新 deb） | fat deb · versioned Provides |
| **CC payload** | L1 overlay + DESTDIR 可复现；Yu meson 路径 | `/opt/agentos-control-center` |
| **agentx-runtime CDN** | 1.3.22（既有） | 替换波次合盘后另批新号 |

## 路径真源

| 角色 | 路径 |
|------|------|
| agentos-x | `AgentOS X/agentos-x` · 宇 `/srv/agentnet-data/src/agentos-x` |
| Sources | `AgentOS X/AgentOS-Sources` · 宇 `/srv/agentnet-data/src/AgentOS-Sources` |
| shell debs | `/srv/agentnet-data/dev/debs/agentos-shell-stack/` |
| CC payload | `/srv/agentnet-data/ws/agentos-cc-build/control-center-L1-payload.tar.gz` |

## 生成命令

```bash
# 本机
echo "agentos-x=$(git -C 'AgentOS X/agentos-x' rev-parse --short HEAD)"
echo "sources=$(git -C 'AgentOS X/AgentOS-Sources' rev-parse --short HEAD 2>/dev/null || echo missing)"
# 宇 shell debs
ls /srv/agentnet-data/dev/debs/agentos-shell-stack/*agentos*.deb
```

## LEDGER 发版必填

每次公开 OTA：系统版 · agentos-x SHA · Sources SHA · shell deb 文件名 · CC payload sha256 · 是否含 base pool。
