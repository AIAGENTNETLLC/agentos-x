# 改造点 · org.agentnet.agentos-x.llm-config.ui

## 产品（kent 2026-07-19 钉死）

| 项 | 口径 |
|----|------|
| 形态 | **AGPK UI 包** · **系统预装 · 不可卸载**（类 macOS 预装 App） |
| 人入口 | `agentos-llm-config` 桌面应用 |
| 后台 | 只调 `agentx-api` `/api/v1/ax/llm/*` |
| **禁止** | **`agentx.html` / Talk HTML 壳** / WebKit 冒充产品窗 · 直写 llm.json/token · 向用户要 `AGENTX_*_OAUTH_CLIENT_ID` |

真源决策：`delivery/DECISION_禁止HTML_Talk壳_LLM配置走AGPK_UI预装_2026-07-19.md`

## 0.6.1 · loopback API 门 + Local-UI 头

| 项 | 说明 |
|----|------|
| 问题 | agentx-api 生产要 `x-principal-id`+HMAC；桌面 UI 无 agent 密钥 → 全 401 |
| UI | 请求带 `X-AgentOS-Local-UI: 1`；`missing_auth_header` 人读提示升级 api |
| 后端 | monorepo agentx-api：`llm_local_ui_open`（loopback bind 默认开）放行 `/api/v1/ax/llm/*` 无 HMAC；有 HMAC 仍走树根 |
| 禁 | `AGENTX_DEV_INSECURE_AUTH=1` 当生产过关 |

**发版**：同一 OTA 必须含 **新 agentx-api** + **llm-config 0.6.1**。

## 0.8.2 · OAuth 登录无响应 / 浏览器失败

| 现象 | 原因 | 修复 |
|------|------|------|
| 点登录「没反应」 | `oauth/login` 同步调厂商（auth.x.ai）最长数十秒，UI 主线程卡死 | **后台线程**请求 + 立即 toast「正在连接…」 |
| 浏览器打不开 | 仅 Popen xdg-open、失败静默 | 多 fallback + 返回错误文案；对话框仍显示码/链接可复制 |
| 只提示含 llm 的怪错 | 出网失败原文难读 | humanize：`device_code_http` / timeout → 明确「厂商授权网不可达」 |

**环境依赖：** 本机须能访问 `auth.x.ai` / `api.x.ai`；代理/防火墙导致 timeout 时 UI 必须可读，不能假死。

## 0.8.1 · OAuth 设备登录（功能过关）

设备登录：

1. start → `user_code` + `verification_uri` / `login_url`；自动复制码 + 开浏览器  
2. poll：`interval + 3s`，floor **8s**（防 `slow_down`）  
3. pending 继续：`pending` / `pending_user` / `authorization_pending` / `slow_down`  
4. 成功：`authorized` / `ok` / `logged_in` / `ok:true`  

**双契约 poll body**（宇 live 与 monorepo 并存）：

| 后端 | login 字段 | poll body |
|------|------------|-----------|
| 宇 live agentx-api | `status=pending_user`，**无** session_id | `{"profile_id"}`（可带 device_code） |
| monorepo `llm_local` | 带 `session_id` | `{"profile_id","session_id"}` |

**建档**：POST profiles 必须带 `id`（UI 从 preset 自动生成）；后端亦允许仅 `preset_id`（id 缺省=preset_id）。  
**OAuth 添加后**：自动弹出设备登录（添加后立即开始登录）。

## 0.6.0 · OAuth 设备配对

只对接三端点：

| 步骤 | 方法 | 路径 | body |
|------|------|------|------|
| 开始 | POST | `/api/v1/ax/llm/oauth/login` | `{"profile_id"}` |
| 轮询 | POST | `/api/v1/ax/llm/oauth/poll` | `{"profile_id"}` 或 `{"profile_id","session_id"}` |
| 登出 | POST | `/api/v1/ax/llm/oauth/logout` | `{"profile_id"}` |

UI 行为：

1. 登录 → 拿 `user_code` + `login_url`（优先）/ `verification_uri*`；`session_id` 可选  
2. 自动复制配对码 + 开浏览器；失败则对话框给可复制链接  
3. 大号可复制配对码；按 设备登录 interval 缓冲 poll；成功关对话框 reload  
4. 超时用 vendor `expires_in`（默认 15 分钟）  
5. xAI/OpenAI **零 env**；`oauth_provisioned===false` **不**引导配 env（视为后端 bug）  
6. 列表：`auth===oauth` 未登录主按钮「登录」；`oauth_logged_in` →「登出」+「OAuth 已登录」

## 交互（非 OAuth）
桌面级 必要能力：列表 · 预设添加 · 启用 · 编辑 · 测连通 · 删除。

## 与 Talk / IM
- Talk/IM **不得**再打开 `agentos-agentx`→HTML  
- 模型配置 = **本独立预装软件**，不是对话窗里的 Tab  

## 版本对齐
- 后端：含 `oauth/poll` + 内置 public client 的 agentx-api（monorepo ~31b9697e0）
- UI：本包 ≥ 0.6.0
- 桌面：同一 OTA 或先后端后 UI；旧 UI 只 login 不 poll → 授权了也收不到 token

## 0.7.0
- 双栏：左预设一键添加 / 右配置列表
- 空态引导 + OAuth 登录流保留
- Local-UI 头 + 0.7.0 版本
