# AgentOS 改造摘要

## panels/agentos（独立「系统更新」）

- 类：`CcAgentosPanel`（`CC_PANEL_REGISTER`）
- 资源：`/org/gnome/Settings/agentos/cc-agentos-panel.ui`
- 契约：AgentOS-Sources **settings-panel-system-ota 0.4.8**
- 行为：
  - Check → `agentos-ota-check`
  - Update now → `agentos-ota-apply` + 每秒 poll **`agentos-ota-status`**（优先，非裸 progress JSON）
  - UI：`human_message` 短句 + **`GtkProgressBar`**（percent / text）
  - **禁止**把 shell 日志 / sudo / JSON 整段塞进副标题
- **永不** `pkill` control-center

## 提权（helpers 侧 · Sources 0.4.8）

1. `sudo -n` NOPASSWD（happy path）
2. `pkexec`
3. zenity/kdialog 密码 + `sudo -S`

## panels/system

- UI 内嵌 OTA 组须 **隐藏**（sole entry = agentos 面板）
- C 绑定见 `patches/0002-…`

## shell

- `agentos` 不得 remap 进 System hub（`patches/0001-…`）

## 桌面

- `gnome-agentos-panel.desktop`：`Categories=…Personalization` · `Exec=agentos-control-center agentos`

## 构建

- 宇：`bash vendor/agentos-control-center/scripts/build-l1-payload.sh`
- 需 host：`gcc` + meson/ninja + g-c-c 46 依赖；**禁止**宇 `/opt` 热更当完成
