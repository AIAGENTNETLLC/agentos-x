# AgentOS X

Agent-native 操作系统（基于 Linux 内核 + **GNOME / agentos-x 产品会话**）。  
在桌面环境运行内置数字人 **AgentX**（设置壳 = control-center · 通讯 = 预装 IM 客户端），  
用自然语言指挥本机：文件 / 系统运维 / 联网 / 任务协作 / 办公套件。

**COSMIC 桌面 / cosmic-applet 已退役（2026-07-20）**，产品路径不再依赖 COSMIC。

本仓是 **AgentOS X 独立自包含产品仓**：共享内核/契约库 vendor 进 `vendor/`，  
可独立 `cargo build` 与烤制可启动 ISO。

## 结构

- `crates/` `apps/` — AgentOS X 本体（runtime / soul / mechanism / office-* / cli / api）
- `vendor/` — vendored 共享依赖（kernel-* / agent-* / contracts）
- `deploy/desktop-image/` — Desktop ISO（GNOME 产品路径 · `build-desktop-iso.sh`）+ 装盘
- `deploy/server-image/` — Server ISO
- `docs/` — 使用说明 + 安装与故障排查

## 构建

```
cargo build --release --bin agentx
# 宇数据盘烤盘；先 PREFLIGHT_PASS
bash deploy/gates/preflight-desktop-iso-bake.sh
bash deploy/desktop-image/build-desktop-iso.sh /path/agentos-x-desktop.iso
```

## 文档

见 `docs/`：AgentOS_X 使用指南 / 安装与故障排除。
