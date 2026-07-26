# 系统 UI 元库（大号基座）

**基线：** AgentOS Desktop + GNOME 46 · **系统服务+UI → OTA** · **软件 → 市场**

## 组件（install-all 全装）

> 🔴 **禁止** `agentx.html` Talk 壳。

| id | ver | 说明 |
|----|-----|------|
| **icon-kit** | **0.2.0** | 产品图标全套 18 名×5 尺寸 + ICON_MAP |
| **app-entry-kit** | **0.4.0** | 入口 desktop · 全 kit Icon= |
| **dock-agentos** | **0.4.0** | favorites：文件/应用/软件/IM/浏览器/终端/设置 |
| applications-browser | **0.2.0** | 已装应用浏览器 |
| software-manager | **0.2.0** | AGPK 市场壳 |
| theme-yaru-agentos | **0.4.0** | 深/浅主题 |
| wallpaper-agentos | **0.5.0** | 深/浅壁纸 |
| window-chrome-gtk | **0.3.1** | 窗控 |
| shell-chrome-gnome | **0.5.5** | 顶栏 + mask 更新 + **系统 IME** + **IM Talk 全局热键** |
| app-entry-kit | **0.4.2** | 入口 desktop · **IM Talk** 名/Talk 图标 |
| settings-shell | 0.3.x | 设置叠层/中文 + 侧栏「系统更新」registry |
| system-update-entry | v2.2 | **不在 components/ui** — `deploy/ota/system-update-entry/`（UpdateManager + agentx upgrade） |
| ~~settings-panel-system-ota~~ | retired | **勿再引入** |
| agentx-llm-config | **0.6.1** | 模型配置预装 UI |
| files-nautilus / terminal-gnome | 0.3.x | 文件/终端 |

## 装

```bash
sudo bash scripts/install-all-ui.sh
agentos-apply-system-ui
./scripts/validate-ui-components.sh
```

**OTA pin 整树**，禁止只打半包。

## Commit 备注

每次 UI 改动 commit **必须** subject+body。交接优先 `git log` 读备注。见仓根 README · monorepo AGENTS §2.2。
