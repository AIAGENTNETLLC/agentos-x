# 改造点 · theme-yaru-agentos 0.4.0

## 上游
- **Yaru** theme（gtk / icon / gnome-shell）
- GNOME 46 `color-scheme`：`prefer-dark` / `prefer-light`

## 产品
| 项 | 口径 |
|----|------|
| 默认 | **深色**（AgentOS 品牌桌面） |
| 人切换 | 设置 → **外观**（GNOME 原生明暗）+ CLI `agentos-theme light\|dark` |
| 强调色 | `accent-color=green`（对齐 Brand `#3DF59A`） |
| 字体 | Noto Sans CJK SC 11 |

## 0.4.0
- 双档 ini：`gsettings-dark.ini` / `gsettings-light.ini`
- `apply.sh dark|light`
- `agentos-theme` CLI（status / toggle）
- 与 wallpaper-agentos 的 `picture-uri` / `picture-uri-dark` 配合：外观切明暗时壁纸自动跟

## 禁止
- 自造整套非 Yaru 主题栈冒充系统主题
- 用外部更新入口当外观入口
