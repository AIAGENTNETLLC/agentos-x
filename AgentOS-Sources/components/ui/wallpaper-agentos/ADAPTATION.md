# wallpaper-agentos 0.5.0

## 上游
- GNOME `gnome-background-properties` + `org.gnome.desktop.background`
- 明暗：`picture-uri`（浅）+ `picture-uri-dark`（深）；随 `color-scheme` 自动切换

## 产品
| 项 | 口径 |
|----|------|
| 默认 | 深色桌面用 `agentos-default.svg`；浅色用 `agentos-light.svg` |
| 人入口 | 设置 → **外观** 选壁纸；切明暗时自动换图 |
| 品牌色 | 深底 `#0C0B0A`/`#24272C` · 浅底 `#E4E2E1` · 强调 `#3DF59A` |

## 视觉基线（kent 认可 · 2026-07-19 · 1.3.15 起）

> 宇 Desktop 现机观感 **通过**，作为 **AgentOS X 默认桌面视觉** 保留。

| 要点 | 说明 |
|------|------|
| 深色 | 近黑画布斜渐变 + 右上 `#3DF59A` 光晕 + 中央三角连续结（金属+信号绿） |
| 浅色 | 暖灰面板 `#F5F5F7`/`#E4E2E1`/`#BFB7B3` + 同系绿光，明暗不割裂 |
| 气质 | 克制、独立系统感；**禁止** OTA 回退 桌面默认杂色壁纸 |
| 基线 | 与 runtime **1.3.15** 清空后 OTA 基线同批 |

## 0.5.0
- 新增浅色壁纸；双 URI apply
- install 不把 gsettings 写到 root；sudo 时写到 `SUDO_USER`
- `apply.sh ensure|force`；登录 apply 链纳入

## Bake
见 `BAKE_HOOK.md`。OTA 下发本包时同一交付回写 ISO overlay。
