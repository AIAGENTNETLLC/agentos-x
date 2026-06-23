# AgentOS X

Agent-native 操作系统（基于 Linux 内核 + COSMIC 桌面）。在标准桌面环境里运行内置数字人
（AgentX·随系统提供的 COSMIC applet 入口），用自然语言指挥它操作本机：文件 / 系统运维 /
联网搜索浏览 / 任务协作 / 办公套件（审批·HR·日历·文档·BI·项目·表单·邮件 + 财税）。

本仓是 **AgentOS X 独立自包含产品仓**：所有依赖（含共享内核/契约库）已 vendor 进 `vendor/`，
可独立 `cargo build` 与烤制可启动 ISO，无需外部 monorepo。

## 结构
- `crates/` `apps/` — AgentOS X 本体（runtime / soul / mechanism / office-* / cli / api / cosmic-applet）
- `vendor/` — vendored 共享依赖（kernel-* / agent-* / contracts）
- `deploy/desktop-image/` — COSMIC 桌面可启动 ISO 构建（`build-desktop-iso.sh`）+ 装盘脚本（`install-to-disk.sh`）
- `docs/` — 使用说明 + 安装与故障排查（中/英）

## 构建
```
cargo build --release --bin agentx
sudo deploy/desktop-image/build-desktop-iso.sh /tmp/agentos-x-desktop.iso
```

## 文档
见 `docs/`：AgentOS_X 使用指南 / 安装与故障排除（中英双语）。
