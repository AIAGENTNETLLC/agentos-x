# AgentOS X 无头服务器版交付形态

## 当前交付：`install-server.sh`

在已有 Linux server（裸金属 / VPS）上安装 headless AgentOS X。

```bash
# 快速安装
sudo bash deploy/server-image/install-server.sh

# 带配置文件（cloud-init 友好）
sudo bash deploy/server-image/install-server.sh --config /etc/agentx/setup.toml

# dry-run 预览步骤
sudo bash deploy/server-image/install-server.sh --dry-run
```

安装完成后运行首配：

```bash
# 方式 A：环境变量
export AGENTX_LLM_BASE_URL=https://api.openai.com/v1
export AGENTX_LLM_MODEL=gpt-4o
export AGENTX_LLM_KEY=sk-...
agentx server-setup

# 方式 B：TOML 文件
agentx server-setup --config /etc/agentx/setup.toml
```

首配完成后启动：

```bash
systemctl start agentx-daemon.service
systemctl status agentx-daemon.service
```

## 安装后服务列表

| Service | 说明 |
|---|---|
| `agentx-pg-init.service` | 嵌入式 PG 首启 initdb（oneshot） |
| `agentx-firewall.service` | nftables default-deny inbound |
| `agentx-daemon.service` | agent 自驱 runtime 常驻进程 |
| `office-suite-api.service` | 办公套件本地 API（127.0.0.1）|

## 与桌面版（os-image-iso）的区别

| | os-image-iso（桌面 GUI） | server-image（无头服务器） |
|---|---|---|
| GUI 依赖 | wgpu / DRM / vello / libseat | 无 |
| 首配方式 | 全屏 TUI firstboot | `agentx server-setup` / env / TOML |
| 安装方式 | 刻盘引导安装（live ISO） | `install-server.sh` 在已有 OS 上装 |
| systemd target | `agentx.target` + seatd | `multi-user.target` |

## 后续方向：裸金属无头 ISO（本轮未做）

裸金属 + cloud-init 自动装盘 ISO（无人值守安装）方向：
- 工具链：`mkosi` 或 `live-build`（Debian-base）
- 启动链：GRUB → initrd → cloud-init → `install-server.sh` → `agentx server-setup`
- cloud-init `user-data` 传入 LLM key / identity / org_no
- 与桌面版 ISO 区别：kernel cmdline 不含 DRM/KMS；无 seatd；无 agentx-gui.service

该方向待后续里程碑实现，不影响当前 `install-server.sh` 交付路径。
