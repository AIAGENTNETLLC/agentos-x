# Agent-facing base OTA CLI (L5-01 · W2)

> **v2.2 更新（2026-07-25）：** 旧 tar 通道（`agentos-ota-apply` / `agentos-ota-check` / `agentos-ota-status` shell helper）已下线。所有 OTA 走 D-Bus 状态机。

| 命令 | 角色 |
|------|------|
| `agentx upgrade check` | 查 channel 是否有可用更新（D-Bus `Check`） |
| `agentx upgrade download` | 下载 OTA bundle 到本地缓存（D-Bus `Download`） |
| `agentx upgrade install` | 写入系统卷 + 创建 btrfs 快照（D-Bus `Install`） |
| `agentx upgrade status` | 显示当前 OTA 状态（D-Bus `GetStatus`） |
| `agentx upgrade reboot` | 重启进入新系统（D-Bus `RequestReboot`，需 `--yes`） |
| `agentx upgrade history` | 列出最近升级历史（D-Bus `GetHistory`） |
| `agentx upgrade diagnostics <id>` | 导出指定 update attempt 失败诊断（D-Bus `GetFailureReport`） |
| `agentx upgrade cancel` | 取消进行中的下载（D-Bus `Cancel`，仅下载阶段允许） |
| **base penetrate** | 一体包内 `base/apply.sh`：先 base-security 再 desktop-base |

Completed 条件（宣称穿透时）：base-security 非 dry_run 成功 + desktop-base assert PASS +（可选）shell agentos-* ii。

**禁止的旧入口（v2.2 起全部 fail-closed 拒绝）：**
- `privileged-settings ota-apply` — REMOVED
- `agentos-ota-apply` / `agentos-ota-check` / `agentos-ota-status` — shell helper，已下线
- 设置面板 shell spawn — 改为 D-Bus 调用 `cloud.aiagentnet.UpdateManager`

回滚路径：升级失败时 GRUB `boot_fallback_count` 自动切 recovery；或主系统健康门禁失败时 boot-commit 主动 `grub-reboot recovery`。

Agent 鉴权：HMAC 本机模型；**禁止**给 agent JWT。
