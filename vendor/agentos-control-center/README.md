# agentos-control-center（设置壳 fork 源码 · 本地仓真源）

| 字段 | 值 |
|------|-----|
| 状态 | source rebuilt 2026-07-19 after a local-only fork was lost |
| 上游 | GNOME / Ubuntu `gnome-control-center` **46.0.1** |
| 产物前缀 | `/opt/agentos-control-center` · 入口 `agentos-control-center` / `agentos-settings` |
| Rule | edit source in this git tree; a live `/opt` hot patch is not a delivery |

## Why this directory exists

An earlier fork lived only on a build host and was never committed. After that tree disappeared, only gresource UI plus a binary remained. This directory is the committable AgentOS overlay; fetch full upstream with the scripts instead of vendoring the entire GNOME tarball.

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

## 一键 L1 产物（build host · DESTDIR · 禁止装现机）

```bash
# on the Linux build host:
bash vendor/agentos-control-center/scripts/build-l1-payload.sh
# → control-center-L1-payload.tar.gz + B7 sha256
# CONTROL_CENTER_PAYLOAD=… VERSION=… bash deploy/ota/build_runtime_ui_ota.sh
```

## 本地开发流程（强制）

```bash
# 1. fetch upstream into a clean worktree
./scripts/fetch-upstream-46.0.1.sh

# 2. 叠 AgentOS overlay
./scripts/apply-agentos-overlay.sh ./build/upstream/agentos-control-center-46.0.1

# 3. 按 patches/ 改 shell + system C，meson 编到 prefix=/opt/agentos-control-center

# 4. commit 本 vendor 目录的一切 AgentOS 文件；上游 tarball 可不入库，但 build 步骤必须可复现

# 5. 打 OTA：CONTROL_CENTER_PAYLOAD=… deploy/ota/build_runtime_ui_ota.sh
# do not treat a strings patch under /opt as source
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

Compile and verify from a checkout of this repository. Ship settings-chrome changes through a signed update, not a live `/opt` edit.
