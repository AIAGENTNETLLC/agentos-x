# 依赖 / 材料包 · 自主品牌化审计（真源）

| 字段 | 值 |
|------|-----|
| 日期 | 2026-07-20 |
| 原则 | 改源码不够；**用户可见身份/材料包必须 AgentOS 化**；Ubuntu 仅技术底座 |

## 分类

| 类 | 含义 | 动作 |
|----|------|------|
| **R 运行时产品** | 用户看到/会话用 | **我方包替换** 或 **身份叠层强制覆盖** |
| **B 品牌材料** | logo/os-release/壁纸/文档/会话名 | **divert + AgentOS 资产** |
| **T 技术底座** | glibc/systemd/apt/驱动 | 可保留 Ubuntu 包 **名**，**禁止**产品叙事 |
| **X 剔除** | 明确 Ubuntu 产品面 | 卸/mask/隐藏 |

## 盘点（Desktop 关键）

| 包/材料 | 类 | 现状 | 目标 |
|---------|----|------|------|
| agentos-mutter | R | 有 | 保持 |
| agentos-gnome-shell | R | 有 | 保持 |
| gdm3 | R/B | Ubuntu 二进制+品牌 | 保留二进制；**品牌/文案/logo 全 AgentOS** |
| ubuntu-session | R/B | 会话名 Ubuntu | **agentos-session 叠层** 优先；隐藏 ubuntu.desktop |
| gnome-session | T/R | 通用 | 会话入口用 agentos-x |
| gnome-control-center | R | Ubuntu 设置 | 入口重定向 agentos-control-center（已有） |
| ubuntu-settings | B | 默认设置/品牌 | **AgentOS gschema + 卸产品钩子** |
| ubuntu-docs | X | 帮助是 Ubuntu | 卸或 NoDisplay |
| ubuntu-wallpapers | B | 壁纸 | 换 AgentOS 纯色/自有壁纸 |
| yaru-theme-* | T/B | 主题引擎可用 | 可用；**文案/默认不称 Ubuntu** |
| gnome-shell-extension-ubuntu-dock | R | 包名 Ubuntu | 功能可留；产品文案 AgentOS Dock |
| plymouth ubuntu-logo | B | 启动 logo | AgentOS mark（login-brand） |
| pixmaps ubuntu-logo* | B | 多处引用 | 覆盖为 AgentOS mark |
| /etc/os-release | B | **仍 NAME=Ubuntu** | **AgentOS X + ID=agentos** |
| ubuntu-keyring | T | 信任锚 | 技术保留 |
| linux-firmware | T | 固件 | 技术保留 |

## 交付物

| 脚本/包 | 职责 |
|---------|------|
| `apply-login-brand.sh` | greeter/pixmaps/plymouth logo |
| `apply-material-rebrand.sh` | **os-release、会话 .desktop、docs、settings 钩子、壁纸** |
| `build-agentos-desktop-identity-deb.sh` | 打 `agentos-desktop-identity` 可安装包（Conflicts 部分 ubuntu 品牌包） |
| package-set | 显式 pin；identity 包进入产品路径 |

## 禁止

- 只换 mutter/shell 二进制却 `/etc/os-release` 仍 Ubuntu  
- 依赖「临时 apt 装 Ubuntu 运行时」当产品完成  
- 用户可见路径展示 Ubuntu 产品名/logo/帮助  
