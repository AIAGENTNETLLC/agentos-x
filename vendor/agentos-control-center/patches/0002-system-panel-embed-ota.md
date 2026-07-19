# Patch note · panels/system — 内嵌 AgentOS OTA 组

## 要求

`panels/system/cc-system-panel.ui` 在原系统页列表后增加 **AgentOS 签名 OTA** 组（与独立 agentos 面板同源契约）：

- ids: `agentos_ota_group`, `agentos_ota_status_row`, `agentos_ota_check_button`, `agentos_ota_apply_button`
- handlers: `on_agentos_ota_check_clicked`, `on_agentos_ota_apply_clicked`

**已恢复的完整 UI 真源（从现机 gresource 抽出）：**

`overlay/panels/system/cc-system-panel.ui`

## C 侧

`cc-system-panel.c` 需：

1. bind 上述 template child / callback（可抽公共 helper 与 `cc-agentos-panel.c` 共用 spawn/poll 逻辑；第一版允许复制 spawn_helper）。
2. **禁止** `pkill` control-center。
3. 调用 `/usr/local/bin/agentos-ota-{check,apply,status}`。

## 文案

- 组标题：系统更新 / System Update  
- 说明：AgentOS 独立系统更新通道（签名 OTA）。不再使用 Ubuntu apt / Software Updater 作为系统升级路径。
