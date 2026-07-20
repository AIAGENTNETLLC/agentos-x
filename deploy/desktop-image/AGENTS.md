# AgentOS X Desktop 烤盘 / 装盘 / OTA 合盘 — 开发指引

> **真源 = 本仓** `AgentOS X/agentos-x`（独立 git · REPO_NAV）。  
> monorepo `产品线/AGENT X/代码/deploy` 仅为历史镜像，**不要**再当烤盘主改点。  
> 宇上 iso-bake 是 **执行工作区**，禁止热改副本当完成。  
> **技能：** `agentnet-iso-bake`（烤前 PRE-FLIGHT）+ **`agentnet-ota-pack-publish`（先 tip 打 OTA）**。  
> **薄 agentx（~23MB、无 `--package`）进 ISO = 整盘废**。  
> **无 PRE-FLIGHT 开烤 = 工程违规 / 禁止 PASS**。

## 同源三角（强制 · 2026-07-20）

> monorepo 真源：`delivery/DECISION_源码_OTA_ISO_同源三角_口径统一_2026-07-20.md`  
> + `delivery/SOP_AgentOS_X_OTA与ISO同源同步_2026-07-18.md`

```text
源码 tip（本仓 agentos-x + AgentOS-Sources）  ← 父
        │
        ├─► 本发 OTA：从 tip 打 agentx-{V}.tar.gz（GATE · 签 · 可选 CDN）
        │
        └─► 本发 ISO：合入 同一 tip + 同一 agentx-{V}.tar.gz
```

| 禁止 | 正确 |
|------|------|
| 扫宇 `agentx-*.tar.gz` 取文件名最新 | 先 tip 打本发 V 包，再 bake |
| OTA 与 ISO 用不同 tip | 同一交付窗口同一 SHA 坐标 |
| CDN latest 当「本发 tip」 | latest = 公网已发；本发可先本地打包装盘 |

## 路径（本机 · REPO_NAV）

| 角色 | 路径 |
|------|------|
| 本仓（引擎+烤盘） | `/Users/kentlee/project/AgentOS X/agentos-x` |
| Sources UI 元库 | `/Users/kentlee/project/AgentOS X/AgentOS-Sources` |
| monorepo brand / IM 产物 | `/Users/kentlee/project/brand` · `产品线/IM产品/...` |
| 宇 agentos-x | `/srv/agentnet-data/src/agentos-x` |
| 宇 **本发** OTA 包 | `/srv/agentnet-data/dev/ota-build/agentx-{V}.tar.gz`（**V=本发**） |

## 关键脚本

| 脚本 | 职责 |
|------|------|
| **`../gates/preflight-desktop-iso-bake.sh`** | **烤前硬门禁 P0–P11**；P3=**本发** OTA 包 |
| `build-desktop-iso.sh` | Desktop ISO；**[0-preflight]** · **[6d] 合本发 OTA** · **[6e] setuid** |
| `desktop-base/install-agentos-desktop-base.sh` | 显式包清单 + adapt（禁 ubuntu-desktop meta） |
| `assert-rootfs-setuid.sh` | setuid/sudoers |
| `apply-ota-package-into-rootfs.sh` | **本发** OTA 合进 rootfs |
| `install-to-disk.sh` | live→裸盘（seed 优先 · 禁 GRUB serial · setuid） |
| `../ota/build_runtime_ui_ota.sh` | **从 tip 打** agentx-runtime tar |

**技能全文：** `agentnet-iso-bake` §0′ · 同源三角。  
**GRUB：** ISO `grub.cfg` 必须 `search --file /boot/vmlinuz`（hybrid EFI）。

## 开烤顺序（强制）

```bash
# 0) 钉 tip：agentos-x + AgentOS-Sources（远端 tip · clean）
# 1) 从 tip 打 本发 OTA（agentnet-ota-pack-publish）→ agentx-{V}.tar.gz GATE
# 2) preflight — 只认本发 V + 本发包
export AGENTOS_RUNTIME_VERSION=V
export AGENTOS_OTA_PACKAGE=/srv/agentnet-data/dev/ota-build/agentx-V.tar.gz
export AGENTX_BINARY=… AGENTX_API_BINARY=… IM_DESKTOP_APP_BINARY=…  # FULL / Linux ELF
export AGENTOS_SOURCES=…/AgentOS-Sources   # HEAD = 远端 tip
bash ../gates/preflight-desktop-iso-bake.sh   # 必须 PREFLIGHT_PASS

# 3) bake（内含第二次 [0-preflight] · 合入同一 OTA 包）
bash build-desktop-iso.sh /path/out.iso
```

## 铁律：setuid / chown

- **禁止** `chown -R agentx` 整棵 rootfs / iso-bake/work/*
- **允许** 仅 `/opt/agentx` · `/home/agentx`
- bake 末：`REPAIR=1` 再 `REPAIR=0` assert，失败 **exit 1**

## 验证

```bash
bash -n ../gates/preflight-desktop-iso-bake.sh
bash -n assert-rootfs-setuid.sh
bash -n apply-ota-package-into-rootfs.sh
bash -n build-desktop-iso.sh
bash -n install-to-disk.sh
bash -n ../ota/build_runtime_ui_ota.sh
```
