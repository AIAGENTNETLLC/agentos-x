# shell-chrome-gnome **0.5.7**

AgentOS X **系统 UI 元库** · GNOME Shell 顶栏/概览策略 + 系统输入/全局热键。

## 装什么

| 制品 | 作用 |
|------|------|
| `defaults/gsettings.ini` | 顶栏/工作区/dock hot-keys |
| `mask-ubuntu-update-surfaces.sh` | 关 Ubuntu 更新面（升级只走 AgentOS） |
| `bin/agentos-im-launch` | 系统入口 → 原生 IM Talk（禁 HTML） |
| `bin/agentos-bind-im-talk-hotkey.sh` | **系统层** 全局热键 Super+Shift+I |
| `bin/agentos-ensure-ime.sh` | **系统层** 出厂 fcitx5 ensure · Super/Ctrl+Space（ibus 仅紧急回落） |
| `defaults/agentos-desktop-ime.sh` | **系统层** 会话 IME env → 默认 fcitx · `/etc/profile.d/` + environment.d |
| `apply.sh` | 用户会话 apply gsettings + 绑热键 |

## 分层（强制）

- **系统层（本包）**：IME 环境、全局唤起 IM Talk、禁 HTML 壳、mask 更新面  
- **应用层（IM Talk）**：产品内 Ctrl 快捷键，**不得**私写系统 gsettings 冒充系统层  

见 `ADAPTATION.md` §0.5.5 · monorepo `DECISION_软件前后台分层…`。

## 验证（元库树，不现机装）

```bash
# 在 AgentOS-Sources 仓根
./scripts/validate-ui-components.sh
test -x components/ui/shell-chrome-gnome/bin/agentos-bind-im-talk-hotkey.sh
test -x components/ui/shell-chrome-gnome/bin/agentos-ensure-ime.sh
test -f components/ui/shell-chrome-gnome/defaults/agentos-desktop-ime.sh
grep -q agentos-bind-im-talk-hotkey components/ui/shell-chrome-gnome/apply.sh
grep -q ensure-ime components/ui/shell-chrome-gnome/apply.sh
```

装机/OTA 路径：`scripts/install-all-ui.sh` 含本组件；会话 `agentos-apply-system-ui`。
