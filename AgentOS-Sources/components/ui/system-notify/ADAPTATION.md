# system-notify UI

| 项 | 口径 |
|----|------|
| Spec | `delivery/SPEC_AgentOS_X_系统通知总线_云端到机_2026-07-20.md` §6 |
| 系统层 | agentos-x `ota_notify` + `/api/v1/ax/notify/*`（**已完成**） |
| 本组件 | **只订阅** API；禁止 UI 自建 CDN 探测当升级 |

## 行为

1. 后台：`agentos-system-notify` 轮询 `unread-count` / 列表；新 `unread`+important → `notify-send`
2. 中心：`--center` Adw 列表；主按钮绑定 `actions` → `POST /api/v1/ax/ota/apply` 等
3. 打开设置：`agentos-control-center agentos` / deeplink

## 验收

- U-N1 `agentx notify poll` 后 toast（有更新时）
- U-N2 中心与 API 一致
- U-N3 立即升级走 apply 契约
- U-N4 dismiss/ack 降 unread
