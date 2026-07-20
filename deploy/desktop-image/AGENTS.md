# AgentOS X Desktop 烤盘 / 装盘 / OTA 合盘 — 开发指引

> **真源 = 本仓** `AgentOS X/agentos-x`（独立 git · REPO_NAV）。  
> monorepo `产品线/AGENT X/代码/deploy` 仅为历史镜像，**不要**再当烤盘主改点。  
> 宇上 iso-bake 是 **执行工作区**，禁止热改副本当完成。  
> **技能：** `agentnet-iso-bake` + 合盘前 `agentnet-ota-pack-publish`。  
> **薄 agentx（~23MB、无 `--package`）进 ISO = 整盘废**。

## 路径（本机 · REPO_NAV）

| 角色 | 路径 |
|------|------|
| 本仓（引擎+烤盘） | `/Users/kentlee/project/AgentOS X/agentos-x` |
| Sources UI 元库 | `/Users/kentlee/project/AgentOS X/AgentOS-Sources` |
| monorepo brand / IM 产物 | `/Users/kentlee/project/brand` · `产品线/IM产品/...` |
| 宇 agentos-x | `/srv/agentnet-data/src/agentos-x` |
| 宇 OTA 包 | `/srv/agentnet-data/dev/ota-build/agentx-{V}.tar.gz` |

## 关键脚本

| 脚本 | 职责 |
|------|------|
| `build-desktop-iso.sh` | Desktop ISO；**[2b] AgentOS 桌面底座制造** · **[6d] 双轨 OTA** · **[6e] setuid** |
| `desktop-base/install-agentos-desktop-base.sh` | **[2b] 入口**：显式包清单 + adapt（**禁** ubuntu-desktop meta） |
| `assert-rootfs-setuid.sh` | setuid/sudoers assert+repair |
| `apply-ota-package-into-rootfs.sh` | 双轨 OTA 合进 rootfs（**先 base 穿透再 UI**） |
| `install-to-disk.sh` | live→裸盘 |
| `privileged-settings.sh` | 本机特权（含 ota-apply） |
| `../ota/build_runtime_ui_ota.sh` | 打 agentx-runtime tar（**含真 base/**） |
| `../ota/base-apply.sh` | OTA 底座穿透：base-security + desktop-base |
| `../server-image/build-server-iso.sh` | Server；**[4s] setuid** |

**决策：** monorepo `delivery/DECISION_AgentOS_X_桌面底座自造与OTA穿透底座_2026-07-20.md`

## 铁律：setuid / chown

- **禁止** `chown -R agentx` 整棵 rootfs / iso-bake/work/*
- **允许** 仅 `/opt/agentx` · `/home/agentx`
- bake 末：`REPAIR=1` 再 `REPAIR=0` assert，失败 **exit 1**

## 双轨

1. 先用 `deploy/ota/build_runtime_ui_ota.sh` 打 **FULL** agentx OTA 包（Sources 默认新路径）  
2. `AGENTOS_OTA_PACKAGE=... AGENTOS_RUNTIME_VERSION=1.3.xx` 再 bake  
3. [6d] 必须 PASS：ota helpers + CC + settings-panel-system-ota  

## 验证

```bash
bash -n assert-rootfs-setuid.sh
bash -n apply-ota-package-into-rootfs.sh
bash -n build-desktop-iso.sh
bash -n ../ota/build_runtime_ui_ota.sh
```
