# AgentOS 改造摘要

## panels/agentos（独立「系统更新」）

- 类：`CcAgentosPanel`（`CC_PANEL_REGISTER`）
- 资源：`/org/gnome/Settings/agentos/cc-agentos-panel.ui`
- 行为：
  - Check → `agentos-ota-check`
  - Update now → `agentos-ota-apply` + 每秒 poll `/tmp/agentos-ota-progress.json` / `agentos-ota-status`
  - Talk → `agentos-agentx` 或 `http://127.0.0.1:18086/talk/`
- **永不** `pkill` control-center

## panels/system

- UI 内嵌同结构 OTA 组（恢复自现机 gresource）
- C 绑定见 `patches/0002-…`

## shell

- `agentos` 不得 remap 进 System hub（`patches/0001-…`）

## 桌面

- `gnome-agentos-panel.desktop`：`Categories=…Personalization` · `Exec=agentos-control-center agentos`
