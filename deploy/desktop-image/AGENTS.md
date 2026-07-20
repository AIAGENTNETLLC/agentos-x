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
| **`../gates/ensure-iso-bake-host-deps.sh`** | **宇宿主一键装齐 mtools/xorriso/grub…**（禁缺件开烤） |
| `../gates/preflight-desktop-iso-bake.sh` | 烤前 P0–P11；**P8 含 mformat/xorriso 硬闸** |
| `build-desktop-iso.sh` | Desktop ISO；[7] squash `-b 1M`+全核；[9] 缺 mformat 拒烤 |
| `apply-ota-package-into-rootfs.sh` | 合入 GATE OTA 包 |
| `../ota/build_runtime_ui_ota.sh` | tip → OTA 包（OTA_VER++） |

## 开烤（仅 kent 已批 ISO_VER）

```bash
# 0) 宿主依赖（宇 root · 只做一次 / 变更后重跑）
sudo bash ../gates/ensure-iso-bake-host-deps.sh
# 日常不要跑下面 — 只打 OTA
export AGENTOS_RUNTIME_VERSION=OTA_VER   # 合入包 version
export AGENTOS_OTA_PACKAGE=…/agentx-OTA_VER.tar.gz
export AGENTX_BINARY=… AGENTX_API_BINARY=…  # FULL
export AGENTOS_SOURCES=…  # tip clean
bash ../gates/preflight-desktop-iso-bake.sh   # P8 必须含 mformat
bash build-desktop-iso.sh /path/agentos-x-desktop-ISO_VER.iso
# 可选加速测试盘: SQUASHFS_COMP=zstd
```

## setuid

只 `chown` `/opt/agentx` · `/home/agentx`；bake 末 assert PASS。

## 发版 commit（强制）

ISO / OTA 发布相关提交必须 **subject+body** 写清版本与 tip（代码源唯一事实源）：

- ISO：`release(iso): ISO_VER=…` + agentos-x@ · Sources@ · OTA_VER/包  
- OTA：`release(ota): OTA_VER=…` + Sources@ · agentos-x@ · artifact  

全文模板：技能 `agentnet-iso-bake` §0″ · `agentnet-ota-pack-publish` §0″。  
禁止 `fix`/`wip` 空 body；禁止只写版本号不写 commit SHA。
