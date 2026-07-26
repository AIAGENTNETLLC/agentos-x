# system-update-entry（v2.2）

替代已退役的 `AgentOS-Sources/components/ui/settings-panel-system-ota`。

| 文件 | 作用 |
|------|------|
| `agentos-system-update` | 人入口：打开 CC/settings 「系统更新」panel，否则 `agentx upgrade check` |
| `agentos-system-update.desktop` | 应用菜单可见入口 |
| `gnome-agentos-panel.desktop` | settings-shell 侧栏 `agentos` panel |

**OTA 路径：** `cloud.aiagentnet.UpdateManager`（agentos-updated）+ `agentx upgrade *`。  
**禁止：** apt、Software Updater、`privileged-settings ota-apply`（已 REMOVED）。

打包：`build_runtime_ui_ota.sh` tip-vertical 段从此目录 stage。
