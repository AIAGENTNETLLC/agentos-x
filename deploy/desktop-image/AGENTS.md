# AgentOS X Desktop 烤盘 / 装盘 / OTA 合盘 — 开发指引

> **真源 = 本仓** agentos-x。技能：`agentnet-iso-bake` · `agentnet-ota-pack-publish`。  
> monorepo 三角：`delivery/DECISION_源码_OTA_ISO_同源三角_口径统一_2026-07-20.md`。

## 版本分治（强制）

| | **OTA_VER** | **ISO_VER** |
|--|-------------|-------------|
| 含义 | runtime / 发包 semver | 镜像产品发版号 |
| 谁定 | **发包自增** | **仅 kent 亲自批准** |
| 频率 | 高（两 ISO 之间可 10–20 次） | 低 |
| 服务 | 已装盘升级 | 新装/空盘 |

```text
ISO_VER=1 ── OTA 多次 ──► ISO_VER=2（kent 批才烤）
已装盘：只吃 OTA · 不重装
```

**agent 禁止擅自定 ISO 发版号。** 日常迭代 **只打 OTA**，不强制烤盘。

## 同源（能力）

- tip 改动能进 OTA；bake 源能烤出同等能力。  
- **批准烤 ISO 时**：合入 **烤时 tip 上 GATE 的** `agentx-{OTA_VER}.tar.gz`（`AGENTOS_RUNTIME_VERSION=OTA_VER`）。  
- 禁止盘上 max 文件名 tar；禁止把 OTA_VER 当成 ISO_VER。

## 路径

| 角色 | 路径 |
|------|------|
| 本仓 | `/Users/kentlee/project/AgentOS X/agentos-x` |
| Sources | `/Users/kentlee/project/AgentOS X/AgentOS-Sources` |
| 宇 OTA 产物 | `/srv/agentnet-data/dev/ota-build/agentx-{OTA_VER}.tar.gz` |

## 关键脚本

| 脚本 | 职责 |
|------|------|
| `../gates/preflight-desktop-iso-bake.sh` | 烤前 P0–P11；P3=合入 OTA_VER 包 |
| `build-desktop-iso.sh` | Desktop ISO |
| `apply-ota-package-into-rootfs.sh` | 合入 GATE OTA 包 |
| `../ota/build_runtime_ui_ota.sh` | tip → OTA 包（OTA_VER++） |

## 开烤（仅 kent 已批 ISO_VER）

```bash
# 日常不要跑下面 — 只打 OTA
export AGENTOS_RUNTIME_VERSION=OTA_VER   # 合入包 version
export AGENTOS_OTA_PACKAGE=…/agentx-OTA_VER.tar.gz
export AGENTX_BINARY=… AGENTX_API_BINARY=…  # FULL
export AGENTOS_SOURCES=…  # tip clean
bash ../gates/preflight-desktop-iso-bake.sh
bash build-desktop-iso.sh /path/agentos-x-desktop-ISO_VER.iso  # 名/标签用 kent 批的 ISO_VER
```

## setuid

只 `chown` `/opt/agentx` · `/home/agentx`；bake 末 assert PASS。
