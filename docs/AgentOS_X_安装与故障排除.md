# AgentOS X 安装指南 + 故障排除

> 面向下载者（装机前必读）。配合系统内置《AgentOS X 使用指南》（装好后在 /opt/agentx/docs/ 或问 agent "怎么用"）。
> 镜像版本 1.0.2 · 下载：https://github.com/AIAGENTNETLLC/agentos-x/releases/tag/1.0.2

---

## ⚠️ 先看：这是什么镜像

**U盘 / 真机 installer ISO** —— 刷到 U 盘 → 从 U 盘启动真实电脑 → 安装到硬盘。
**不是云盘镜像**：阿里云 / 腾讯云 ECS **无法用控制台安装**这个 ISO（它是真机安装器，不是云盘格式）。要装真实电脑 / 工控机 / 迷你主机。

---

## 一、安装指南

### 第 1 步 · 下载 + 校验（务必校验，防下载损坏）
下载 `agentos-x-full.iso`（约 1.3G），并校验 SHA256。
**权威 SHA256 值见 release 页**（每次重烤会变·以 release 页公布值为准）：
https://github.com/AIAGENTNETLLC/agentos-x/releases/tag/1.0.2

- **Windows**（PowerShell）：`Get-FileHash agentos-x-full.iso -Algorithm SHA256`
- **macOS**：`shasum -a 256 agentos-x-full.iso`
- **Linux**：`sha256sum agentos-x-full.iso`

对不上 = 下载损坏，重新下载。

### 第 2 步 · 刷写到 U 盘（≥ 4GB·会清空 U 盘）
- **跨平台推荐**：[balenaEtcher](https://etcher.balena.io/)（图形化·Win/Mac/Linux 都行·选 ISO → 选 U 盘 → Flash）。
- **Windows**：[Rufus](https://rufus.ie/)（选 ISO·分区类型 GPT·目标 UEFI）。
- **macOS / Linux**（命令行·`/dev/diskN` 换成你的 U 盘·**别选错盘**）：
  - macOS：`diskutil list` 找 U 盘 → `diskutil unmountDisk /dev/diskN` → `sudo dd if=agentos-x-full.iso of=/dev/rdiskN bs=4m`
  - Linux：`lsblk` 找 U 盘 → `sudo dd if=agentos-x-full.iso of=/dev/sdX bs=4M status=progress oflag=sync`

### 第 3 步 · 从 U 盘启动
1. 插 U 盘，开机狂按 boot menu 键（常见：F12 / F2 / Esc / Del，看主板）。
2. 选 U 盘（带 "UEFI" 前缀的项）启动。
3. 进不去？进 BIOS/UEFI 设置：
   - **Secure Boot** 关掉（部分机器需要）。
   - 启动模式选 **UEFI**（非 Legacy/CSM）。
   - 启动顺序把 U 盘排前。

### 第 4 步 · 安装到磁盘（图形安装器）
开机进入 AgentOS X 安装器：
1. 选语言 → 选目标磁盘（**会清空该盘·选对**；U 盘本身不可选为安装目标）。
2. 确认（红色警告页二次确认）。
3. 等进度条到 100% → 完成。

### 第 5 步 · 重启 → 首次配置
拔 U 盘，重启进入已装系统的**首次配置**（图形界面）：
1. **网络**：DHCP / 静态 IP / WiFi。
2. **时区**。
3. **LLM**：填云端大模型的 协议 / base_url / 模型 / API key（agent 的大脑）。
4. **身份激活**：在线注册 或 离线模式。
5. **办公套件许可证**（如需办公套件·离线两步激活）：
   - 屏幕显示**本机硬件锚**（一串 hex）→ 复制到我们网站换取 license → 输回。
   - 没有有效 license，办公套件锁住（系统其它功能正常）。

### 第 6 步 · 开始用 = 跟它说话
配置完进入对话界面，直接用自然语言让 agent 做事（联网搜索 / 办公 / 装软件 / 协作）。详见系统内《使用指南》。

---

## 二、故障排除

| 现象 | 原因 / 解决 |
|---|---|
| **SHA256 对不上** | 下载损坏 → 重新下载（换网络/换浏览器） |
| **U 盘刷写失败** | 换刷写工具（balenaEtcher 最稳）/ 换 U 盘 / U 盘 ≥4GB |
| **开机不从 U 盘启动** | boot menu 选带 UEFI 的 U 盘项；BIOS 关 Secure Boot、选 UEFI 模式、U 盘排启动首位 |
| **启动后黑屏 / 花屏** | 显卡无 f16 时自动走 CPU 软渲（预期·首帧会上屏，稍慢）；确认显示器接对接口（HDMI/DP）；老显卡可换接口/换屏试 |
| **装完重启又进了安装器** | 没拔 U 盘 / BIOS 启动顺序还指向 U 盘 → 拔 U 盘或把硬盘排首位 |
| **首配网络连不上** | WiFi 选对 SSID/密码；有线确认网线+DHCP；静态 IP 填对网关/DNS |
| **agent 不回话 / 报未配置** | LLM 没配好（协议/base_url/模型/key 缺一不可）；key 失效或余额不足；网络不通 |
| **办公套件打不开 / 提示未激活** | 没装有效 license → 走第 5 步离线两步激活（硬件锚→网站换 license→输回）；换了机器 license 失效（license 绑硬件锚·一机一证） |
| **想装到云 ECS** | 装不了 —— 这是真机 installer ISO，不是云盘镜像。云主机请等后续「云盘镜像」形态 |

---

## 三、数据与安全说明
- 你的数据在**本地**（系统内置数据库自洽·无需依赖云）。
- 办公套件数据**静态加密**，密钥由你的 license 派生 —— 没有有效 license，本地办公数据无法读取（防盗用）。
- 系统升级走 OTA（签名验证·拒降级）。

---

## 四、需要帮助
- 系统装好后，直接问屏幕里的 agent "怎么用"，它会读《使用指南》回答。
- 发布页 / 校验值：https://github.com/AIAGENTNETLLC/agentos-x/releases/tag/1.0.2
