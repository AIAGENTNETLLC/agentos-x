# CLAUDE.md — AgentOS X 独立仓 工作守则

本仓 = **AgentOS X 独立自包含产品仓**（从 AgentNet monorepo 抽离·vendor 共享依赖）。
AgentOS X 的全部开发从此在本仓进行，不再回 monorepo。

## 🔴 文档外暴露政策（最高优先级）

> 🔴 **三条铁律（2026-07-18）**：双轨同步 OTA⟷ISO · 发版只走公开签名 OTA · 系统更新独立定制（非 apt）。  
> 真源 monorepo：`delivery/SOP_AgentOS_X_OTA与ISO同源同步_2026-07-18.md`（若本仓在 monorepo 外，仍以 monorepo delivery 为准）。  
> 🔴 **每次开发强制技能**：monorepo `.grok/skills/agentnet-system-dev-flow/SKILL.md`（`/agentnet-system-dev-flow`）— **任何升级只走公开 OTA** · **验证完宇回退** · 禁未批准现机落地。  
> 🔴 **分工（kent 2026-07-19）**：本仓 **系统服务 / OTA / bake / runtime / API** 为主开发面；**Desktop UI** 交 UI 工程师。落地即 **commit + push**（`main` → Forgejo），禁止堆未推改动。  
> 🔴 **UI 元库（kent 2026-07-21 · 并入本仓）**  
> **规范**：本仓 **`AgentOS-Sources/`**（in-tree · 无独立 git）。  
> 兼容 symlink：`AgentOS X/AgentOS-Sources` → 本仓该目录。宇：`/srv/agentnet-data/src/agentos-x/AgentOS-Sources`。  
> tip = 本仓 Forgejo **`agentnet/agentos-x`**。禁止再开独立 Sources 仓。  

本仓有公开远端（GitHub）。**只准公开：使用说明 + 故障排查指南**（`docs/` 下中英文档）。
内部设计稿、架构决策、契约对账、施工方案、工作记忆、delivery gate 报告——**一律不进本仓、不外暴露**。
新增文档前先判断：是给最终用户看的使用/排查文档吗？不是就不放进来。

## 执行边界

- 本机只做临时短链编译检查（`cargo check`）；不把本机产物当交付事实源。
- 所有 release 编译 / 烤 ISO / 上传发布 / 长链验证在**宇上（example-server-01, 192.0.2.10）**进行。
- 报告结果写清执行位置：`本机临时短链检查` 或 `宇上执行`。
- 本机编译垃圾（target/）随手清，大体量编译上宇。

## 交付判定

不算完成：局部测试过 / mock / dry-run / 代码写完没跑。
算完成：`cargo build --release` 真过 + `build-iso.sh` 自检全通过 + 真机/VM 验证证据。blocked ≠ PASS。

## Vendor 纪律

`vendor/` 是 vendored 共享库（kernel-* / agent-* / contracts）。改 vendor 代码要标清楚是本仓本地修改；
上游 monorepo 对应库若有更新，按需手动同步（本仓已与 monorepo 解耦，不自动联动）。

## 提交纪律

commit 只 stage 自己改动的文件；宇上 build 前先确认在 main。  
**只 push 宇 Forgejo** `agentnet/agentos-x`（`origin` / `forge`）。  
分支 main-only。Sources 改动随本仓 tip，**不**单独 push。

## 国内构建避坑

宇在国内：playwright 拉 chromium 走 npmmirror 国内镜像（见 build-iso.sh·已钉 1.50.1 + cn.bing）。
web.search 默认 cn.bing.com（www.bing.com 国内 302 空结果）。
