# 改造点 · settings-panel-system-ota

## 上游
- GNOME Settings **panel** 扩展模型（`X-GNOME-Settings-Panel`）
- 现机：`gnome-agentos-panel.desktop` · Name=系统更新 · `Exec=agentos-control-center agentos`
- 面板控件：`agentos_ota_check_button` / `agentos_ota_apply_button`（binary 内嵌于 control-center）

## 产品铁律
- 用户可见「系统更新」= **AgentOS 签名 OTA**
- **系统更新主路径** = AgentOS 签名 OTA
- **唯一人入口** = 设置侧栏 **「系统更新」**（`agentos` 面板）
- **禁止** 设置 → **系统** hub 再嵌一套检查/立即升级（双入口）

## 0.4.7 · 收敛 System hub 双入口（发版用）

| 项 | 说明 |
|----|------|
| **Bug** | `install.sh` 末尾用了未定义的 `$HERE` → hide 脚本从未安装/执行 |
| **修** | `$ROOT`；安装 `hide-system-panel-ota-group.sh` → `/usr/local/lib/agentos-x/` + `agentos-hide-system-panel-ota`；root 安装时强制跑 hide |
| **Bake 真源** | `overlay/cc-system-panel.ui` 内 `agentos_ota_*` 全部 `visible=False`；OTA 编 control-center **必须**用此 overlay |
| **现机** | 元库 install 后对已装 ELF 做同长 gresource 补丁；失败则下一发 L1 重编壳 |

**验收：** 打开设置 → 侧栏有「系统更新」可升级；**系统** 页 **没有** 检查更新/立即升级。

## 联调（Wave C · 0.4.0）
| 面 | 真源 |
|----|------|
| 状态 | `GET http://127.0.0.1:18086/api/v1/ax/ota/status` |
| 检查 | `GET …/ota/check` |
| 应用 | `POST …/ota/apply {"confirm":true}` |
| CLI 回退 | `agentx upgrade --to-version V --package pkg --ota-manifest latest.json` |
| Index | `{AGENTOS_OTA_BASE_URL}/{product}/{channel}/latest.json` |

Helper 脚本（本包 `bin/` → 安装为 `agentos-ota-{status,check,apply}`）供 agent / smoke / 未来控制中心外挂调用。

## 元库目标
- 面板文案中英 + 状态机契约
- UI 只展示/触发，不实现签名验签网络栈


## 0.4.1 · panel copy catalog + helper i18n

| 项 | 说明 |
|----|------|
| `copy-catalog.json` | 面板全部中英 UI 文案契约 → control-center **公开 OTA 改 binary** 时对齐 |
| `templates/cc-agentos-panel.ui.template` | UI 结构模板（handlers = on_agentos_ota_*） |
| `bin/ota-i18n.sh` | helpers 人类可读中英提示（stderr）；JSON 仍 stdout |
| desktop Comment | AgentOS 签名 OTA |
| 禁止假 PASS | CDN 无 latest.json → exit 2 source_missing |

Binary 内嵌串重建必须走 **签名 OTA + bake 双轨**，本包不替换 control-center binary。

## 0.4.2 · 可观测升级 · 提权路径 · 禁自杀 UI

| 项 | 说明 |
|----|------|
| **问题** | 立即升级 pkexec fire-and-forget + `pkill control-center` → 密码后界面像卡死 |
| **进度** | `/tmp/agentos-ota-progress.json`；`agentos-ota-status` 合并 API + progress |
| **提权** | **优先** `sudo -n privileged-settings ota-apply`（烤盘 NOPASSWD）；否则 **等待** pkexec（不杀面板） |
| **统一路径** | UI/CLI/API 最终都落到 root：`privileged-settings ota-apply` → `agentx upgrade --package --ota-manifest`（含 system-ui 落盘） |
| **禁止** | `pkill agentos-control-center`；无进度的 fire-and-forget |

控制中心 binary 侧建议：点「立即升级」后 **poll** `agentos-ota-status`（1s）直到 `apply_state=completed|failed`，**不要**关面板。

## 0.4.3 · 「点立即升级没反应」根因与修复（2026-07-19）

### 系统里实际怎么做（点击链路）

```
设置 → 系统更新(CcAgentosPanel)
  → 检查: g_spawn_sync 跑 curl|python 拉 latest.json → agentos_ota_set_status(stdout)
  → 立即升级: set_status("已启动升级（需确认管理员权限）…")
              g_spawn_async(/bin/bash -c APPLY_SCRIPT)   ← 异步，面板不再更新
              APPLY_SCRIPT → agentos-ota-apply → (sudo -n|pkexec) privileged-settings
                           → agentx upgrade + control-center/ + system-ui/
```

### 根因（为何「没反应」）

1. **Apply 异步 fire-and-forget**：binary 只设一次状态「已启动升级…」，**不 poll** 进度。
2. **提权丢 session**：`sudo`/`pkexec` 清掉 `DISPLAY`/`DBUS_SESSION_BUS_ADDRESS` → **pkexec 弹窗出不来** → 用户感觉死了。
3. **旧 apply 先走 API**：非 root 的 agentx-api 半成功/失败被误读，随后提权失败静默。
4. **无桌面通知**：spawn 失败才写「无法启动升级」；提权卡死时面板停在「已启动…」。

### 0.4.3 修复（helpers · 本仓）

| 项 | 改动 |
|----|------|
| `ota-apply.sh` | **提权优先**；pkexec/sudo **显式回传 DISPLAY/DBUS/XDG_RUNTIME**；`notify-send` 开始/失败/完成；日志 `/tmp/agentos-ota-ui.log` |
| `ota-check.sh` | API 失败则 **CDN fallback**；stdout 兼容面板「远端 %s build…」格式 |
| binary 串 | 下一发 OTA 补丁：PATH+绝对路径调 agentos-ota-apply + 日志（仍建议 C 侧改 poll） |

### 验收

- 点立即升级 → **桌面通知**「开始系统升级」；若需密码 → **pkexec 窗**可见  
- 失败 → critical 通知 + `/tmp/agentos-ota-ui.log`  
- 进度文件 `/tmp/agentos-ota-progress.json` 持续更新


## 0.4.8 · 人机进度条 + 提权密码回退（kent）

### 提权
1. **主路径**：`sudo -n` NOPASSWD → **免密**（bake 修好 setuid 后）
2. **回退**：`pkexec` 管理员确认窗
3. **再回退**：`zenity --password` / kdialog + `sudo -S`
4. 技术原因只写 `/tmp/agentos-ota-ui.log`

### 进度 UI 契约
- `agentos-ota-status` 输出 `human_message` + `progress_bar{percent,text,visible}`
- **禁止**把 sudo/路径/日志刷进状态行
- control-center **必须 L1** 接 `GtkProgressBar`（模板 `cc-agentos-panel.ui.template`）

### A4 壳
定版 CC 仍须 L1；本包 helpers 可先发，进度条完整视觉靠壳 binary。

## 0.5.0 · 为什么盘上看不到「检查更新」

| 原因 | 盘上只有 `gnome-agentos-panel.desktop`，`agentos-control-center` **未编入** agentos 面板 UI（strings 无「检查更新」）→ 点系统更新空白。 |
| 修复 | 独立 `agentos-system-update`（Check + Apply）+ desktop 直指该程序；不依赖 CC L1 重编。 |
| 长期 | CC L1 仍应合入 overlay panel；standalone 保留作可靠入口。 |
