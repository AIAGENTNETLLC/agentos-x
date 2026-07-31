# shell-chrome-gnome

## 上游
- gnome-shell 46 (Ubuntu 24.04)
- 现机：Wayland session · ubuntu-dock · 顶栏时间/网络/电源

## 改造
1. 保留 GNOME 概览（Super）与顶栏状态区  
2. **关闭** Ubuntu 更新面作为系统升级入口（与 OTA 铁律一致）  
3. hot-corners / 时钟格式与 theme 包协调  

## 禁止
- 从零重写 shell
- 恢复 第三方系统更新器 为系统更新主 CTA


## 0.5.3 · 禁 HTML 壳（硬门禁）
- 覆盖 `agentos-agentx` → 禁止 WebKit/agentx.html
- `agentos-im-launch` 只启原生 agentnet-im-app，禁止 HTML fallback 产品路径
- 禁用/改名盘上 agentx.html、talk.html

## 0.5.5 · 输入 / 全局热键 · 系统层归属（对齐前后台分层）

| 能力 | 归属 | 不在哪 |
|------|------|--------|
| 中文 IME 环境 | **本组件** `/etc/profile.d/agentos-desktop-ime.sh` + bake fcitx5 | IM 应用私有 env 冒充系统 |
| 唤起 IM Talk 全局热键 | **本组件** `agentos-bind-im-talk-hotkey`（apply 时注册） | IM 进程启动时乱写 gsettings |
| IM 产品内快捷键 | **IM Talk 应用**（egui KeyboardShortcut · 仅 Ctrl 组合） | 系统 shell 重写聊天快捷键 |
| 桌面入口 Name/Icon | **app-entry-kit** 模板 | 热装手改 desktop 当交付 |

## 0.5.7 · fcitx5 真可用（事故：env=fcitx 但 daemon 未起）

| 现象 | 根因 | 修法 |
|------|------|------|
| 中文输不进去 | `GTK_IM_MODULE=fcitx` 而只有 `ibus-daemon`；缺 `fcitx5-frontend-gtk*`；GNOME sources 写了 `ibus/libpinyin` 但未装引擎 | `agentos-ensure-ime` 起 fcitx5 + profile 拼音 + autostart；package-set 补 frontend；sources 改 xkb-only |
| 切输入法键不清 | GNOME Super+Space 抢键；fcitx 未配 TriggerKeys | fcitx `Super+space` + `Control+space`；GNOME switch-input-source 让出 Super+Space |
| 快捷键半残 | productize 未 ensure 系统键 | ensure-ime 收口 overview/app grid/IM Talk 热键 |

**切换中文：** `Super+Space` 或 `Ctrl+Space`  
**唤起 IM Talk：** `Super+Shift+I`

原则（`DECISION_软件前后台分层`）：
- **A 服务核心** = IM API / 会话；**B 桌面元库** = shell-chrome + app-entry
- 禁止每个产品私有一套「系统输入/系统热键」分叉

## 0.5.6 · OS 接线表（agentos-x c8c8685 / 95bd3dc · Sources a1eb0c9）

| 面 | OS 留的点 | UI 接法 | 判定 |
|----|-----------|---------|------|
| 电源默认 | `90_agentos-desktop` power keys | 本文件 gsettings.ini **同值** + 设置「电源与睡眠」 | ✅ 已对齐 suspend/1800/900 |
| 空闲不抢 | logind `IdleAction=ignore` | UI **只改 gsettings**，不写 logind | ✅ 分层正确 |
| 设置打开 | bake `[3cc]` multi-path wrapper + assert | settings-shell **0.3.6** 始终装 `agentos-settings` | ✅ x.0.1 根因修对 |
| OAuth | agentx-api `/llm/oauth/*` | llm-config 0.8.2 异步 + 契约 | ✅ 接线对；出网环境另责 |
| 语言 | region 面板 | Spec 钉死 · 实现待批 | ⏳ 契约/资源未全扫 |

**设置面板丢失（x.0.1）根因与修复是否对：**  
根因 = wrapper 仅当 CC 已存在才写 → `Exec=agentos-settings` 无命令。  
OS bake + Sources 0.3.6 改为 **始终落地 wrapper + 多路径 + zenity 失败** + bake fail-closed：**对。**
