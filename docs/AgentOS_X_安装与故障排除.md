# AgentOS X 安装指南 + 故障排除

> 面向下载者（装机前必读）。装好后系统内另有《AgentOS_X_使用指南》（`/opt/agentx/docs/`，或直接问 agent）。
>
> **现网 ISO（公开免费）**  
> - CDN：`https://downloads.aiagentnet.cloud/agentos-x/`  
> - 文件：`agentos-x-desktop.iso` · `agentos-x-server.iso`（及同名 `.sha256`）  
> - 部署说明（公网真源）：`https://docs.aiagentnet.cloud/downloads` · 中文 `https://docs.aiagentnet.club/downloads`  
> - 营销站下载页：`https://www.aiagentnet.cloud/downloads`（国内站对应 club）

---

## ⚠️ 先看：这是什么镜像

| 版 | 文件 | 装哪里 |
|---|---|---|
| **Desktop** | `agentos-x-desktop.iso` | 个人电脑 / 工作站（GNOME · agentos-x 会话） |
| **Server** | `agentos-x-server.iso` | 服务器 / 无头 / 云 VM（Web 控制台） |

**U 盘或本机引导工具启动的 installer ISO** —— 下载到电脑后，可以：

1. **写 U 盘** 再启动安装，或  
2. **不必额外 U 盘**：在 Windows/Linux 用本机引导工具（如 [Ventoy](https://www.ventoy.net/)）从硬盘上的 ISO 启动，再装到目标盘。

**不是**云厂商「系统盘镜像」：阿里云/腾讯云等控制台通常不能把本 ISO 直接当系统盘挂载装机。

安全四件套（ClamAV / Lynis / fail2ban / host-probe）**不预装**，装完后从 AGPK 市场按需装。

---

## 一、下载 + 校验（务必校验）

```bash
# Desktop
curl -fLO https://downloads.aiagentnet.cloud/agentos-x/agentos-x-desktop.iso
curl -fLO https://downloads.aiagentnet.cloud/agentos-x/agentos-x-desktop.iso.sha256
shasum -a 256 -c agentos-x-desktop.iso.sha256

# Server
curl -fLO https://downloads.aiagentnet.cloud/agentos-x/agentos-x-server.iso
curl -fLO https://downloads.aiagentnet.cloud/agentos-x/agentos-x-server.iso.sha256
shasum -a 256 -c agentos-x-server.iso.sha256
```

- **Windows（PowerShell）**：`Get-FileHash agentos-x-desktop.iso -Algorithm SHA256`，与 `.sha256` 文件对照。  
对不上 = 下载损坏，重新下载。

---

## 二、启动安装器（二选一）

### A. 硬盘引导（Windows / Linux · 不必 U 盘）

1. 把对应 ISO 下载到本机硬盘。  
2. 用 **Ventoy**（或同类）：制作 Ventoy 分区/盘 → 把 ISO 拷进去 → 重启从 Ventoy 启动 → 菜单选该 ISO。  
3. Linux 也可用 GRUB loopback 等方式从本地 ISO 启动。  
4. 进入安装器后，**目标磁盘选真正要安装系统的盘**，不要误抹只放了 ISO 的分区。

### B. U 盘

- **跨平台**：[balenaEtcher](https://etcher.balena.io/)  
- **Windows**：[Rufus](https://rufus.ie/)（GPT + UEFI）  
- **macOS / Linux（dd）**：  
  - macOS：`diskutil list` → `diskutil unmountDisk /dev/diskN` → `sudo dd if=agentos-x-desktop.iso of=/dev/rdiskN bs=4m`  
  - Linux：`lsblk` → `sudo dd if=agentos-x-desktop.iso of=/dev/sdX bs=4M status=progress oflag=sync`  

### 从介质启动

1. 开机按 boot menu（F12 / F2 / Esc / Del）。  
2. 选带 **UEFI** 前缀的项。  
3. 进不去：BIOS 关 **Secure Boot**；启动模式 **UEFI**。

---

## 三、安装向导

- Desktop：GRUB → **Install AgentOS X Desktop** → 语言 / 磁盘 / 用户密码 → 完成重启。  
- Server：GRUB → **Install AgentOS X Server** → 磁盘 / 网络 / root 密码 → 无头重启。

---

## 四、首次配置 · LLM（用户自备）

对话**需要你自己的** API Key / Base URL / 模型；**不强制**平台注册。

| 协议 | Base URL 示例 | 模型示例 |
|---|---|---|
| OpenAI Chat Completions | `https://api.openai.com/v1` 或兼容端 | `gpt-4o` / `deepseek-chat` |
| OpenAI Responses | 厂商文档 | 按厂商 |
| Anthropic Messages | `https://api.anthropic.com` | Claude 系列 |

- **Desktop**：AgentX applet → 设置 → 填协议/URL/模型/Key → 保存。  
- **Server**：`ssh -L 18086:127.0.0.1:18086 root@IP` → 浏览器 `http://localhost:18086` → LLM 配置。  

配置落盘：`/opt/agentx/llm.json`（0600）。

```bash
curl -sS "$BASE_URL/chat/completions" \
  -H "Authorization: Bearer $API_KEY" -H "Content-Type: application/json" \
  -d '{"model":"'"$MODEL"'","messages":[{"role":"user","content":"ping"}]}'
```

---

## 五、桌面输入 / 驱动（装完后）

| 项 | Desktop | Server |
|---|---|---|
| 中文 IME | Fcitx5 预装 + 自启 | 不装（SSH/控制台足够） |
| 语音 | `voice.model.ensure` 按需下模型 | 不做产品面 |
| 驱动闭环 | `driver.diagnose` → `ensure` / `install` | 同左 |

驱动常用：

```text
driver.diagnose
driver.ensure
driver.install mode=apt packages=["linux-firmware"]
driver.install mode=ubuntu-drivers action=devices
driver.install mode=ubuntu-drivers action=autoinstall
driver.install mode=download url=https://… sha256=… modprobe=…
```

## 六、故障排除

| 现象 | 处理 |
|---|---|
| Secure Boot / 进不了安装器 | 关 Secure Boot；UEFI 启动项 |
| 选错盘 | 安装会抹目标盘；确认不是 Ventoy/ISO 专用区 |
| firstboot 卡住 | TTY；`journalctl -b -u firstboot -u agentx-daemon`；先网络后 LLM |
| 代理无响应 | 查 `llm.json`；curl 上游；Key 额度与出网 |
| 控制台打不开 | `systemctl status agentx-api`；隧道；勿裸奔 18086 |
| 图形会话起不来 | Ctrl+Alt+F2；`journalctl -u gdm -b` · 确认 `Session=agentos-x` |
| 内嵌 PG | 清 `postmaster.pid`；权限；重启 `agentx-pg-init` |

支持与详版：docs 站 `/downloads` · 营销站 `/downloads`。
