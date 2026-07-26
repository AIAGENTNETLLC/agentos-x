# AgentOS 改造摘要

## panels/agentos（独立「系统更新」）

- 类：`CcAgentosPanel`（`CC_PANEL_REGISTER`）
- 资源：`/org/gnome/Settings/agentos/cc-agentos-panel.ui`
- **v2.2 契约：** D-Bus consumer of `cloud.aiagentnet.UpdateManager`（agentos-updated 系统服务）
- 行为：
  - Check → D-Bus `Check`
  - Download → D-Bus `Download`
  - Install → D-Bus `Install`（写入系统卷 + 创建 btrfs 快照）
  - Reboot → D-Bus `RequestReboot`
  - Status/History/Diagnostics/Cancel → 对应 D-Bus 方法
  - UI：`human_message` 短句 + `GtkProgressBar`（percent / text）
  - **禁止**把 shell 日志 / sudo / JSON 整段塞进副标题
  - **禁止** spawn 任何 shell helper（旧 `agentos-ota-check` / `agentos-ota-apply` / `agentos-ota-status` 已下线）
- **永不** `pkill` control-center

## 重装系统（v2.2 新增）

- 「重装系统」面板区域，调用 D-Bus `prepare_reinstall`
- 「清空所有数据」开关（全量重装）→ 弹二次确认
- 「一键备份到 sda1」按钮 → D-Bus `backup_to_data_disk`
- 「回滚到升级前版本」按钮（仅 upgrade-in-progress 标记存在时显示）→ D-Bus `request_rollback`

## 提权（已废弃）

- 旧：`sudo -n` NOPASSWD → `pkexec` → zenity 密码 + `sudo -S`
- **v2.2：** 面板不再需要提权，所有 OTA 操作通过 D-Bus 由 agentos-updated 系统服务执行（service 以 root 运行，受 polkit 管控）

## panels/system

- UI 内嵌 OTA 组须 **隐藏**（sole entry = agentos 面板）
- C 绑定见 `patches/0002-…`
