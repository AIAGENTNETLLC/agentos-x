# 改造点 · dock-agentos

## 上游
- `gnome-shell-extension-ubuntu-dock`（Ubuntu Dock）
- 现机另见 `dash-to-dock@micxgx.gmail.com` enabled

## 产品钉死（kent 会话 · 2026-07-18/19）

| 入口 | desktop id | 说明 |
|------|------------|------|
| 文件 | `agentos-files` | 第一位 |
| **应用程序** | `agentos-applications` | **第二位** · 已装 App 网格 · **不是** 设置→应用 |
| **软件** | `agentos-software` | **AGPK 商店** · 对标 App Store 装新软件 · **独立 Dock** |
| Talk | `agentos-talk` | 人机对话 |
| 浏览器 | `agentos-browser` | |
| IM | `agentos-im` | |
| 终端 | `agentos-term` | |
| 设置 | `agentos-settings` | 系统设置 / OTA |

历史 FINAL 01 曾为五键（文件/终端/设置/浏览器/IM）；后续补 **Talk**，再补 **应用程序 + 软件商店** 独立入口。  
**禁止**：Dock 缺商店/应用程序 → 用户只能钻进设置找「应用」。

## 元库
- `defaults/favorites.json` — 收藏真源  
- `install.sh` — 系统 dconf 默认 + lock（防用户级冲掉）  
- `apply.sh` — 会话 gsettings 对齐  

## 与设置边界
- **设置 → 应用** = GNOME 默认应用/权限，**不是** 应用程序浏览器，**不是** 软件商店  
- 装新软件 / 浏览已装 = Dock 上 **软件** / **应用程序** 两个独立图标  
