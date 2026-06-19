# AgentOS X

Agent-native 操作系统（基于 Linux 内核 + 自渲染图形栈）。开机即进 agent 全屏对话，
用自然语言指挥内置数字人（AgentX）操作本机：文件 / 系统运维 / 联网搜索浏览 / 任务协作 /
办公套件（审批·HR·日历·文档·BI·项目·表单·邮件 + 财税）。

本仓是 **AgentOS X 独立自包含产品仓**：所有依赖（含共享内核/契约库）已 vendor 进 `vendor/`，
可独立 `cargo build` 与烤制可启动 ISO，无需外部 monorepo。

## 结构
- `crates/` `apps/` — AgentOS X 本体（runtime / soul / mechanism / interaction / office-* / cli / api）
- `vendor/` — vendored 共享依赖（kernel-* / agent-* / contracts）
- `deploy/os-image-iso/` — 可启动 ISO 构建（`build-iso.sh`）
- `docs/` — 使用说明 + 安装与故障排查（中/英）

## 构建
```
cargo build --release --bin agentx
sudo deploy/os-image-iso/build-iso.sh /tmp/agentos-x-full.iso
```

## 文档
见 `docs/`：AgentOS_X 使用指南 / 安装与故障排除（中英双语）。
