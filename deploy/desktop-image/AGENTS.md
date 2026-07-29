# AgentOS X Desktop tip-only 烤盘 / 装盘 — 开发指引

> **真源 = 本仓** agentos-x。技能：`agentnet-iso-bake` · `agentnet-ota-pack-publish` · `agentnet-qemu-vm-hygiene`。
> 三角口径：`delivery/DECISION_源码_OTA_ISO_同源三角_口径统一_2026-07-20.md`。

## 版本分治（强制）

| | **OTA_VER** | **ISO_VER** |
|--|-------------|-------------|
| 含义 | 已装盘升级包 semver | 新装镜像产品发版号 |
| 谁定 | 可自增；公开发版须 kent 批准 | **仅 kent 亲自批准** |
| 频率 | 高；两个 ISO 之间可多次 | 低 |
| 服务 | 已装盘升级 | 新装/空盘 |

**agent 禁止擅自定 ISO 发版号。** 日常迭代不强制重烤 ISO；OTA 未批也禁止打包、签名或上传。

## 同源（能力）

- tip 是能力父：同一 tip 分别装配 OTA 与 ISO bake 源。
- 批准烤 ISO 时，从锁定的 tip 直接装配；`AGENTOS_RUNTIME_VERSION` 只可作为版本戳。
- 正式烤盘必须 `unset AGENTOS_OTA_PACKAGE`，并记录 `bake_policy=no_ota_tar_reapply`。
- 禁止把 OTA tar 再覆盖进 ISO rootfs；禁止盘上按最大版本号猜 tar；禁止把 OTA_VER 当 ISO_VER。

## 固定路径

| 角色 | 路径 |
|------|------|
| 本仓 | `/Users/kentlee/project/AgentOS X/agentos-x` |
| Sources（**in-tree · 无独立 git**） | `…/agentos-x/AgentOS-Sources` |
| 兼容 symlink | `AgentOS X/AgentOS-Sources` → `agentos-x/AgentOS-Sources` |
| 宇 Sources | `/srv/agentnet-data/src/agentos-x/AgentOS-Sources` |

**远端 tip = Forgejo `agentnet/agentos-x`**（Sources 随该 tip，**无独立 Sources SHA**）。禁止再 clone 独立 Sources 仓。路径缺失、agentos-x remote 不符、HEAD 未对齐 tip 或工作树 dirty 时，停止并报告 kent；禁止自动 stash/reset/clean。

## 关键脚本

| 脚本 | 职责 |
|------|------|
| **`../gates/ensure-iso-bake-host-deps.sh`** | 宇宿主依赖门禁；禁缺件开烤 |
| `../gates/preflight-desktop-iso-bake.sh` | 点火前门禁；路径、tip、FULL、宿主依赖、**单槽装盘主路径**、no-tar |
| `build-desktop-iso.sh` | Desktop ISO；入口会再次执行 preflight |
| `install-to-disk.sh` | **v2.2 装盘主路径**：单槽 + recovery（autoinstall + GUI） |
| `install-to-disk-ab.sh` | **DEPRECATED**；默认不烤入；`AGENTOS_BAKE_INCLUDE_LEGACY_AB=1` 才装；autoinstall 另需 `AGENTOS_ALLOW_AB_INSTALL=1` |
| `../ota/build_runtime_ui_ota.sh` | tip → OTA 包；与 ISO 分轨 |
| `../ota/system-update-entry/` | 系统更新人入口（替代已删 `settings-panel-system-ota`） |

**已删 / 禁止再引入：** `apply-ota-package-into-rootfs.sh`（tip-only bake；禁 OTA tar 盖盘）。

## 开烤回执（未齐不得进入长构建）

Grok 必须先明确列出并核验：

1. kent 对本次 `ISO_VER` 的明确批准，以及 Desktop/Server variant。
2. agentos-x 绝对路径、HEAD SHA、branch、`status --porcelain`、remote URL（**含 in-tree Sources**；无独立 Sources SHA）。
3. FULL `agentx` / `agentx-api` 二进制，以及 UI、**IM（`assert-im-desktop-binary` 同源 PASS · 禁旧 preinstall md5 `36a8a37c…`）**、控制中心输入；禁 lite、mock、占位产物。
4. 宇已加载 `/etc/profile.d/agentnet-dev.sh`，构建位于 `/srv/agentnet-data/dev` 与 `/srv/agentnet-data/src`，宿主依赖和 PGvector 已通过。
5. `WORK_DIR=/srv/agentnet-data/iso-bake/work/desktop`、`ISO_OUT=/srv/agentnet-data/iso-bake/out/...iso`、日志 `…/logs/`；足够磁盘、无冲突 `.partial`，并由 flock 串行化。
6. 共享 A+C apt 池 `/srv/agentnet-data/dev/caches/apt/{archives,offline-pool}` 已 seed，记录两池 deb 数量；默认 `AGENTOS_APT_CLEAN_ARCHIVES=0`。`WORK_DIR/rootfs` 会被清理，不得冒充缓存。
7. `AGENTOS_OTA_PACKAGE` 已清空；输出策略为 `bake_policy=no_ota_tar_reapply`。
8. 无残留 QEMU、监听端口或占用镜像，并已准备任务结束时执行和验证 `QEMU_OFF`。

任一项缺失或无法证明，必须在长构建前失败，不能边烤边补。

## 开烤（仅 kent 已批 ISO_VER）

```bash
source /etc/profile.d/agentnet-dev.sh
sudo bash ../gates/ensure-iso-bake-host-deps.sh
export AGENTOS_RUNTIME_VERSION="${AGENTOS_RUNTIME_VERSION:-$ISO_VER}"
export AGENTOS_SOURCES=/srv/agentnet-data/src/agentos-x/AgentOS-Sources
# tip 对账走 agentos-x remote（默认 forgejo/forge/origin）
export WORK_DIR=/srv/agentnet-data/iso-bake/work/desktop
export AGENTOS_APT_CACHE_ROOT=/srv/agentnet-data/dev/caches/apt
export AGENTOS_APT_CLEAN_ARCHIVES=0
unset AGENTOS_OTA_PACKAGE
export AGENTX_BINARY=/absolute/path/to/full/agentx
export AGENTX_API_BINARY=/absolute/path/to/full/agentx-api
export ISO_OUT=/absolute/unique/path/agentos-x-desktop-${ISO_VER}.iso
bash ../gates/preflight-desktop-iso-bake.sh
bash build-desktop-iso.sh "$ISO_OUT"
```

不得把示例中的变量占位符原样用于正式构建。可选测试盘压缩参数不能用于绕过任何产品门禁。

## 验收与收尾

- setuid 只处理 `/opt/agentx`、`/home/agentx`；bake 末端 assert 必须 PASS。
- 构建/RECEIPT、真实安装或 autoinstall、桌面会话/渲染、R2 对象/CDN 必须分成四项报告，互不替代。
- 谁启动 QEMU 谁关闭；结束必须给出 `QEMU_OFF` 证据。
- 未经批准不得上传正式 R2、更新公开指针或把试机状态当成交付态。

## 发版 commit（强制）

ISO / OTA 发布相关提交必须用完整 subject + body 写清版本、两仓 SHA、原因、验证与发版状态标签：

- ISO：`release(iso): ISO_VER=…` + agentos-x@ + Sources@ + 可选 runtime stamp + `bake_policy=no_ota_tar_reapply`
- OTA：`release(ota): OTA_VER=…` + Sources@ + agentos-x@ + artifact/checksum/CDN

全文模板以 `agentnet-iso-bake` 与 `agentnet-ota-pack-publish` 为准。禁止 `fix`/`wip` 空 body，禁止用构建成功冒充发布或安装完成。
