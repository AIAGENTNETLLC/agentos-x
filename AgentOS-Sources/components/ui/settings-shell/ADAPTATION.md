# 改造点 · settings-shell

## 上游
- **Ubuntu / GNOME**: `gnome-control-center` 46.x（Noble）
- 现机交付：`/opt/agentos-control-center` + wrapper `agentos-settings`

## 已做改造（现机事实）
1. 产品入口名「系统设置」· `agentos-settings.desktop`
2. 注入 `XDG_DATA_DIRS` 指向 fork 资源
3. 关闭 Ubuntu 更新主路径叙事（系统更新走 AgentOS OTA 面板）
4. 主题随 **Yaru-dark**

## 元库目标（0.1+）
- 面板注册契约：`X-GNOME-Settings-Panel` + desktop 元数据规范
- 侧栏分组/搜索可配置
- 中英界面随系统语言
- 禁止再套一层无面板能力的空壳 Settings

## 禁止
- 从零重写全部设置页
- 把 外部包管理器/第三方系统更新器 装回「系统更新」

## 0.3.8 · 设置面板侧栏（2026-07-21）

| 问题 | 修复 |
|------|------|
| GNOME46 设置闪退 | panel `.desktop` 须 `X-GNOME-Settings-Panel` **+** System/Personalization/Account 子类；`normalize_panel_categories_file` |
| 电源与睡眠「不出现」 | 无 stock 时 **install i18n overlay** 为 `gnome-power-panel.desktop`；Categories→SystemSettings |
| 设置打不开（x.0.1） | 0.3.6+ **始终** 落地 `agentos-settings` |
| tip 仓 | **agentos-x** in-tree Sources（**无独立 Sources SHA**） |

仍需 CC **编入对应 panel 模块** 才能点开内容页；desktop 只解决侧栏注册。

## 0.3.2 gettext interior (M12)

| 项 | 值 |
|----|-----|
| 上游 | Ubuntu `language-pack-gnome-zh-hans-base` · `gnome-control-center-2.0.mo` |
| 改造 | 不装 g-c-c 包；把 `.mo` 装入 AgentOS fork **LOCALEDIR** `/opt/agentos-control-center/share/locale` |
| domain | `gnome-control-center-2.0`（与 binary appdata/translation 一致） |
| 备选 | 系统 langpack 路径若包内无 vendored mo |
| 禁止 | apt-get install gnome-control-center 覆盖 fork |
