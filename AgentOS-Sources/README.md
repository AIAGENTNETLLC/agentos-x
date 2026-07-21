# AgentOS Sources（in-tree · agentos-x）

> **2026-07-21：** 本目录 **不是** 独立 git 仓。归属 Forgejo **`agentnet/agentos-x`** tip。  
> 路径：`agentos-x/AgentOS-Sources/` · monorepo 兼容 symlink `AgentOS X/AgentOS-Sources`。  
> 改 UI / 模块 = 在 **agentos-x** 仓 commit + push Forgejo。

## What lives here

| Pack class | Path | Examples |
|---|---|---|
| **Language packs** | `lang/` | `lang-zh-CN` |
| **Tool / OS components** | `components/` | ubuntu base tools, build-essential, rust/node meta |
| **System UI components** | `components/ui/` | settings shell, OTA panel, dock, Yaru theme, app entries |
| **Catalog** | `catalog/` | index |

## 🔴 Commit 备注铁律（全员 · 交接优先）

> **kent 2026-07-19**：每次 commit **必须** subject + **body 备注**（改了什么 / 为什么 / OTA·验收影响）。  
> **每个人**开干与接手前先 `git log` 读 body；**交接人员优先看 commit 备注**，再读 Spec/LEDGER。  
> 禁止空 message / 单字 `fix`/`wip`。与 monorepo `AGENTS.md` §2.2 · `CLAUDE.md` 同规。

## System UI meta-library（**本仓专职 = UI 线**）

- **改造** Ubuntu/GNOME 优秀组件进 `components/ui/`（商店壳、应用浏览器、图标、settings 叠层/OTA **脚本与契约** 等）
- **系统组件 vs 软件组件** 分轨；Talk/IM 产品 UI 不混进系统强制包
- 首批见 [`components/ui/README.md`](components/ui/README.md)
- **桌面视觉基线**：`wallpaper-agentos` 0.5.0（kent 认可 2026-07-19 · 1.3.15 起默认桌面）

### 角色边界（钉死 · 越界少管）

| 本仓 UI **做** | 本仓 UI **不做**（归 agentos-x / OTA） |
|----------------|----------------------------------------|
| 元库组件 + `install-all-ui.sh` | `agentos-control-center` **C/GTK 源码与 ELF** |
| ui-wire / copy-catalog / ota-*.sh 契约 | UpgradeExecutor、打 tar、签名、CDN `latest.json` |
| 交接单 **A 段** | 交接单 **B 段**、正式 **LEDGER 发版行**（OTA 写） |
| 本地 git 改 Sources 并 push | 宇上 `/opt` 热更当开发 |

详情见对接文档文首 **「角色边界」**。

## OTA 对接文档（产品效果 + 交接 + 台账 + **角色**）

| 文档 | 用途 |
|------|------|
| **[`docs/OTA对接_系统UI元库_给OTA工程师.md`](docs/OTA对接_系统UI元库_给OTA工程师.md)** | **角色边界** · §〇 一体升级效果 · 齐套打包 · 流程 · 禁止半包 |
| **[`docs/OTA_交接单_模板.md`](docs/OTA_交接单_模板.md)** | UI→OTA **A** / OTA→全员 **B**（谁填谁写清） |
| **[`docs/OTA_PACK_LEDGER.md`](docs/OTA_PACK_LEDGER.md)** | **OTA 每次打包后**追加一行并 commit/push（UI 只读） |

**产品钉死：** 一次系统 OTA = 后端 + UI 元库 +（设置交互有变则必须）**定版 control-center binary** 同 version 交付。  
未在 LEDGER 留痕、或只升元库不升设置壳却宣称设置交互已升级 → **对接未完成 / 验收 FAIL**（U4 = OTA/壳线责任；UI 用 A4 钉要求）。

## What does **not** live here

| Artifact | Official host / 责任方 |
|---|---|
| **System ISO** | R2 `downloads.aiagentnet.cloud/agentos-x/` · bake = agentos-x |
| **System OTA 包 / 签名** | CDN `…/ota/` · **OTA 线**（台账备注可在本仓 LEDGER） |
| **control-center 主程序** | **agentos-x** 编 + OTA 打进包 |
| **AGPK market apps** | [`AGPK-MARKET`](https://github.com/AIAGENTNETLLC/AGPK-MARKET) |

## Related

- Hosting: monorepo `delivery/DECISION_AgentOS_公开源托管分工_R2镜像_GitHub模块包_2026-07-18.md`
- Git map: `delivery/DECISION_Git托管_Forgejo 代码主远端 + GitHub 仅 AGPK与Forgejo_2026-07-18.md`
- OTA 铁律: monorepo `delivery/SOP_AgentOS_X_OTA与ISO同源同步_*.md`
