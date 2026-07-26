# agentos-control-center（设置壳 fork 源码 · 本地仓真源）

| 字段 | 值 |
|------|-----|
| 状态 | **源码重建 2026-07-19**（原宇 `~/ws/agentos-settings-src` 整树丢失后本地重写） |
| 上游 | GNOME / Ubuntu `gnome-control-center` **46.0.1** |
| 产物前缀 | `/opt/agentos-control-center` · 入口 `agentos-control-center` / `agentos-settings` |
| 铁律 | **只在本 git 仓改源码**；宇只编译/验证；**禁止宇上热更当开发** |

## 为什么在这里

2026-07-18 fork 只活在宇 `/home/agentx/ws/agentos-settings-src/…`，**未进 git**。  
热更/搬家后整树消失。会话与 `_recovery/` 只剩 gresource UI + 二进制。  
本目录 = **可 commit 的 AgentOS 改造面**；完整上游用脚本拉取，不把整包强塞进 monorepo 历史（可选 LFS/子模块）。

## 目录

```text
vendor/agentos-control-center/
├── README.md                 ← 本文件
├── overlay/panels/agentos/   ← 【完整重写】OTA 面板 C/UI/meson/desktop
├── overlay/panels/system/    ← 从现机 gresource 恢复的 system 页 UI（含 OTA 组）
├── patches/                  ← shell / system C 合入说明（待打真实 diff）
├── scripts/fetch-upstream-46.0.1.sh
├── scripts/apply-agentos-overlay.sh
└── _recovery/                ← 考古碎片（ui/desktop），不是构建真源
```

## 一键 L1 产物（宇 · DESTDIR · 禁止装现机）

```bash
# 宇上（数据盘 work）：
bash vendor/agentos-control-center/scripts/build-l1-payload.sh
# → control-center-L1-payload.tar.gz + B7 sha256
# CONTROL_CENTER_PAYLOAD=… VERSION=… bash deploy/ota/build_runtime_ui_ota.sh
```

## 本地开发流程（强制）

```bash
# 1. 拉上游（本机或宇的干净 worktree，结果要回写/可复现）
./scripts/fetch-upstream-46.0.1.sh

# 2. 叠 AgentOS overlay
./scripts/apply-agentos-overlay.sh ./build/upstream/agentos-control-center-46.0.1

# 3. 按 patches/ 改 shell + system C，meson 编到 prefix=/opt/agentos-control-center

# 4. commit 本 vendor 目录的一切 AgentOS 文件；上游 tarball 可不入库，但 build 步骤必须可复现

# 5. 打 OTA：CONTROL_CENTER_PAYLOAD=… deploy/ota/build_runtime_ui_ota.sh
# 禁止：在宇 /opt 上 strings 补丁完事
```

## 契约对齐

- **v2.2 更新：** 旧 `settings-panel-system-ota` shell helper 已下线（`agentos-ota-check` / `agentos-ota-apply` / `agentos-ota-status` 全部 REMOVED）
- 面板现在通过 D-Bus `cloud.aiagentnet.UpdateManager` 调用 `agentos-updated` 系统服务（见 `panels/agentos/cc-agentos-panel.c`）
- **禁止** `pkill` 设置进程；**禁止** spawn 任何 shell helper

## 重建范围（诚实）

| 已在 git | 仍待合入完整上游树后编译验证 |
|----------|------------------------------|
| `panels/agentos/*` 完整 C/UI | `cc-window.c` 禁 remap 的真实 diff |
| system `cc-system-panel.ui` 恢复 | `cc-system-panel.c` OTA handler 绑定 |
| 脚本 + 文档 + recovery | meson 全树 + 安装 prefix 配方 |

编译验证在 **宇上从本仓 rsync/git 拉源码后** 做；验证完回退；发版走公开 OTA。
