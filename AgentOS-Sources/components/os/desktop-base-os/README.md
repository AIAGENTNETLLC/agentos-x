# desktop-base-os · AgentOS 桌面底座（OS 层 · 替换波次）

| 字段 | 值 |
|------|-----|
| 决策 | monorepo `delivery/DECISION_AgentOS_X_桌面底座自造与OTA穿透底座_2026-07-20.md` · 自建 mutter/shell |
| **实现真源** | `AgentOS X/agentos-x/deploy/desktop-image/desktop-base/` |
| Shell 产品包 | `agentos-mutter` + `agentos-gnome-shell`（**不是** Ubuntu mutter/gnome-shell） |
| OTA 替换 | `agentos-x/deploy/ota/apply-shell-stack-from-pool.sh` via `base-apply` |
| 规则 | 可改上游；**禁止**原装 `ubuntu-desktop-minimal`；**禁止**产品路径 apt 装 Ubuntu shell |

本目录是 **Sources 侧入口/文档 + install 转发**。  
制造与替换以 **agentos-x deploy** 为准（bake/OTA 同源）。

## 版本映射

见 agentos-x `deploy/VERSION_MAP.md`（Sources SHA ↔ 系统版 ↔ shell/CC）。

## install

```bash
bash install.sh   # root：优先跑 agentos-x adapt / OTA stage
```

落盘证据：

- `/etc/agentx/desktop-base.manifest`
- `/etc/agentos-release`
- `/etc/agentx/shell-stack.replaced`（OTA/bake 装 agentos shell 后）
