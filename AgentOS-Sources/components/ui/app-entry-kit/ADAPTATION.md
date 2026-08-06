# 改造点 · app-entry-kit

## 上游
- FreeDesktop `.desktop` + icon theme
- 应用本体：Nautilus / gnome-terminal / browser / 产品 IM·Talk

## 现机入口
| desktop | Name | Exec |
|---------|------|------|
| agentos-files | 文件 | nautilus |
| agentos-term | 终端 | gnome-terminal |
| agentos-browser | 浏览器 | agentos-browser |
| agentos-settings | 系统设置 | agentos-settings |
| agentos-im | IM | agentnet-im |
| agentos-talk | IM Talk | agentos-im-launch |

## 元库目标
- 统一 Name[zh_CN]/Icon 命名 / StartupWMClass
- Dock favorites 列表可版本化
- 与软件组件（Talk/IM）边界：入口在此，业务 UI 另轨

## 0.3.3 Talk 图标处理

- 源：`brand/derived/mark-flat-512.png`
- **禁止** Dock 直接贴整图（深色场 + 缩放下色带）
- 处理：抠场透明 · 保留金属 RGB 渐变 · soft alpha edge · LANCZOS 导出 48/64/128/256/512 · 轻阴影
- IM：独立聊天气泡，与 Talk 品牌结区分
