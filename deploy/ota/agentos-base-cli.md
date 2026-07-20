# Agent-facing base OTA CLI (L5-01 · W2)

| 命令 | 角色 |
|------|------|
| `agentx ota check` / `agentos-ota-check` | 查 runtime latest（人+agent） |
| `agentx ota apply` / `agentos-ota-apply` | 应用签名 OTA 包 |
| `agentos-ota-status` | 进度（设置壳 poll · agent 可读） |
| **base penetrate** | 一体包内 `base/apply.sh`：先 base-security 再 desktop-base |

Completed 条件（宣称穿透时）：base-security 非 dry_run 成功 + desktop-base assert PASS +（可选）shell agentos-* ii。

Agent 鉴权：HMAC 本机模型；**禁止**给 agent JWT。
