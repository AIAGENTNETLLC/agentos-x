# COSMIC Panel + AgentX Applet

让 cosmic-panel 的 bar 渲出来，并把 AgentX applet 内嵌进 panel bar。

## 关键修复（2026-06-20）

cosmic-panel 配置 `plugins_center` / `plugins_wings` 走 cosmic-config（每个 key 一个
RON 文件）。字段类型：

- `plugins_center: Option<Vec<String>>` → RON 必须写 `Some(["net.agentnet.CosmicAppletAgentX"])`
- `plugins_wings: Option<(Vec<String>, Vec<String>)>` → 无翼写 `None`

**坑**：写裸数组 `["net.agentnet.CosmicAppletAgentX"]` 会被 cosmic-config 解析失败
→ 重置为 `None` → panel 启动后 `plugins_center` 读出 `None` → 不加载任何 applet
→ bar 空白（或不渲）。必须用 `Some([...])` 包裹。

修复后实测：panel 读到 `Some([...])` → 经 `freedesktop_desktop_entry::default_paths()`
找到 `net.agentnet.CosmicAppletAgentX.desktop`（file_stem 精确匹配 applet id）
→ 读 `Exec=cosmic-applet-agentx` → spawn applet 进程（`pgrep applet-agentx` = 1）。

## applet 发现机制（cosmic-panel 源码 wrapper_space.rs:spawn_clients）

1. 读 config `plugins_left/center/right`（名字 = .desktop file_stem）
2. 遍历 XDG default_paths 找 file_stem 匹配的 .desktop
3. 读 `Exec` + `X-CosmicApplet` 等扩展键，经 wayland socket pair spawn

applet id `net.agentnet.CosmicAppletAgentX` = .desktop 文件名去扩展名。
.desktop 需装在 `~/.local/share/applications/` 或 `/usr/share/applications/`，
含 `X-CosmicApplet=true` + `Exec=cosmic-applet-agentx`（binary 在 PATH）。

## 已验证 / 未收口

- ✅ panel bar 渲出来（顶栏全宽 dark strip + exclusive zone 把窗口下推）
- ✅ panel 读 `Some([...])` 配置并 spawn AgentX applet 进程
- ⚠️ applet icon 在 winit-nested 后端下未可见绘制（applet 进程活、surface 未画 icon）
- 🔴 真 DRM/KMS scanout 当前不可用：物理显示器断开（DP-1/2/3 + HDMI 全 disconnected，
  无 modes），cosmic-comp KMS 后端报 "Backend initialized without output" 起不来。
  截图只能走 winit-nested（weston headless → cosmic-comp winit），而 winit 后端
  截图需 ext-image-copy-capture（自编 grim-src/build/grim 支持）；`~/cosmic-build/grim`
  那个二进制走的是 wlr-screencopy，cosmic-comp 不支持 → 必须用 grim-src/build/grim。

## 跑法

真显示器接好后用 KMS 后端（cosmic-final.sh 路径，真 scanout + grim 截图）。
无显示器时走 winit-nested 验证 applet spawn（见 run-winit-session.sh）。
