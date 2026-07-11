# AHCP — Agent-Human Capability Parity Standard

| 字段 | 值 |
|---|---|
| **标准名** | AHCP（Agent-Human Capability Parity） |
| **中文名** | 人机能力对等 · 命令面标准 |
| **版本** | **1.0.0**（正式协议 · 2026-07-11） |
| **状态** | 生效中 · 已公开 |
| **正式协议稿** | `AHCP_PROTOCOL_v1.0.md` + `ahcp/protocol-v1.json` |
| **参考样板** | `ahcp/samples/browser/`（`org.chromium.Chromium` 完整桌面浏览器 · **Partial** 诚实覆盖） |
| **公开文档** | `https://docs.aiagentnet.cloud/#ahcp` |
| **权威** | 对外符合性以 **Protocol 1.0** 为准；本文保留设计说明与拍板记录 |
| **宿主产品** | AgentOS X（及消费同一运行时的 Agent 交付物） |
| **开放意图** | 规范开放；实现与适配由平台 + 生态共同完成，不垄断实现 |

---

## 0. 一句话

> **任何软件，人能用到什么地步，agent 就能用到什么地步。唯一区别：人使用键鼠（及触控等人类输入），agent 使用命令。**

功能对等，接口换元。

---

## 1. 公理（Normative）

### A1 · 能力对等

对符合本标准的软件适配包，**人对该软件可达的全部功能**，agent 必须同样可达。  
禁止用「部分适配」「先支持核心功能」冒充已符合 AHCP 完整符合（见 §3 挂牌等级）。

### A2 · 接口换元

| 主体 | 交互载体 |
|---|---|
| 人 | 键鼠、触控、语音等人机输入（典型为 GUI） |
| agent | **命令面**（结构化、可机读、可调用的 Command） |

不对等的是输入形态，不是能力边界。

### A3 · 完成判据

同一任务，人经官方/常规人机路径完成 ⟺ agent **仅通过命令面**完成，产物语义一致。  
验收以 **Parity Tasks（对等任务集）** 为准，不以「有过 demo」「代码里有 tool」为准。

### A4 · 生态可实现

本标准只约束**形状、对等与验收**。  
不强制语言、传输协议或必须由 AgentNet 自研。第三方可按本标准发布适配包并申请挂牌。

---

## 2. 术语

| 术语 | 定义 |
|---|---|
| **软件（Software）** | 被适配的目标程序或服务（桌面应用、套件、CLI 产品、本地服务等） |
| **人接口** | 面向人的操作面（GUI、向导、快捷键等） |
| **命令（Command）** | 一条可机读调用：稳定 `id`、入参 schema、出参 schema、错误语义 |
| **命令面（Command Surface）** | 该软件全部人对等功能所对应的命令集合及其元数据 |
| **适配包（Adaptation Package）** | 使软件符合 AHCP 的交付物：命令面实现 + 功能清单 + 对等任务 + 证据 |
| **功能（Feature）** | 人通过该软件可完成的一项可观察能力（菜单/工作流/导出/设置等可达结果） |
| **对等任务（Parity Task）** | 同时给出「人路径」与「agent 命令路径」及期望产物的验收用例 |
| **实现路径** | 命令面背后的技术：原生 API/CLI/插件、或过渡性 UI 驱动等 |

---

## 3. 挂牌等级

| 等级 | 含义 | 要求 |
|---|---|---|
| **AHCP Full** | 完整符合 | 软件内**全部**人对等功能均已声明且可命令到达；Parity Tasks 覆盖声明功能；无静默缩水 |
| **AHCP Partial** | 部分符合（过渡） | 必须显式列出**未覆盖功能**；不得宣传为 Full；名称与清单须带 `partial` |
| **AHCP Experimental** | 实验 | 允许 `implementation=ui-drive` 占比高；须标注脆弱性与平台限制 |

默认对外「符合 AHCP」**仅指 Full**。Partial / Experimental 必须写明等级。

---

## 4. 规范要求（S0–S4）

### S0 · 功能清单（必须声明软件内所有功能）

适配包**必须**提供机器可读 + 人可读的功能清单，枚举该软件内**全部**人对等功能，不得只报「亮点子集」而默示已全覆盖。

每条功能至少包含：

- `feature_id`（稳定 id）
- `title` / `description`（人话说明）
- `human_path`（人如何做到：菜单/快捷键/面板路径摘要）
- `commands[]`（实现该功能所需的一条或多条 Command id）
- `side_effects`（读 / 写盘 / 网络 / 外发 / 计费 / 不可逆 …）
- `sensitivity`（`low` | `operator` | `approval`）

**规则：**

1. **全量声明**：清单 = 软件人对等功能全集（相对该软件公开能力/人手册可达集）。  
2. **禁止静默缩水**：清单有而命令不可达 = 不合规。  
3. **Partial 例外**：仅 AHCP Partial 可省略部分功能，但省略项必须列入 `uncovered_features[]`，且不得领取 Full。  
4. **版本绑定**：清单绑定 `software_name` + `software_version`（或版本范围）；软件大版本升级须重验或升适配包版本。

### S1 · 命令面

1. 清单中每一功能，必须能由命令面完成（单命令或可文档化的命令序列）。  
2. 每条 Command 必须具备：
   - `id`（推荐反向 DNS 或 `vendor.software.action`）
   - `input_schema` / `output_schema`（JSON Schema 或等价）
   - 错误码与可重试性说明
   - `implementation`：`native` | `cli` | `http` | `mcp` | `plugin` | `ui-drive` | `other`
3. **传输不限**：CLI、本地 RPC、HTTP、MCP tool、插件 SDK 等均可，只要对运行时呈现为统一 Command 形状。  
4. **禁止**：仅有 GUI、无可调用命令面，却宣称符合 AHCP。

#### S1.1 · UI 驱动（推荐默认：过渡允许）

| 项 | 规则 |
|---|---|
| 默认目标 | **原生/稳定命令面**（API、CLI、官方插件、无头模式） |
| 过渡允许 | `implementation=ui-drive`（用命令编排键鼠/无障碍树/CV 等驱动 GUI） |
| 强制 | 清单与每条相关 Command **必须**标注 `implementation=ui-drive` |
| 验收 | 仍须通过同一 Parity Tasks；不得因 UI 驱动降低对等要求 |
| 挂牌 | 以 ui-drive 为主力实现时，最高默认 **Experimental**；若任务稳定通过且声明脆弱面，可申 Partial/Full（由挂牌方审计） |
| 禁止 | 把未标注的 ui-drive 伪装成 `native` |

### S2 · 对等性

1. **可达对等**：清单内每一功能，人路径与 agent 命令路径均可完成。  
2. **结果对等**：产物类型与业务语义一致（允许中间步骤不同）。  
3. **禁止假对等**：名称像、实际能力窄（例如宣称「剪辑」却只能裁 3 秒）= 不合规。  
4. **Parity Tasks**：适配包必须附带任务集；Full 等级下，任务集须覆盖清单功能（可按风险抽样规则由挂牌方定义最低覆盖率，但**不得默示未测功能已通过**）。

### S3 · 可观测与可控

对人「看得见、停得下、拿得到结果」，命令面须提供对应能力（可按功能裁剪，但写操作类必须有）：

| 人类侧常见能力 | 命令面要求 |
|---|---|
| 看到进度/状态 | 查询状态或流式事件（若操作非瞬时） |
| 取消 | 可中止的长任务须有 cancel |
| 得到结果 | 明确交付物句柄（路径、uri、resource id、预览） |
| 确认危险操作 | 高敏命令声明 `sensitivity=approval`，由宿主策略决定是否人批 |

### S4 · 安全、身份与审计

1. 调用方身份可区分（人 principal / agent principal）；审计记录谁在何时调了哪条命令。  
2. agent 权限**不大于**该软件给人开启的能力边界；不因「是 agent」默认提权。  
3. 副作用与敏感级必须在清单中声明；宿主可按策略拒绝或门禁。  
4. agent **不得**被授予「仅因自动化方便」而超越人对等权限的隐藏接口（后门不算 AHCP）。

---

## 5. 适配包清单格式（机器可读摘要）

推荐文件名：`ahcp.surface.json`（或等价 YAML）。逻辑字段如下（实现可扩展，不得删减必填语义）：

```json
{
  "ahcp_version": "0.1.0",
  "badge": "full",
  "software": {
    "name": "example.editor",
    "version": "1.2.0",
    "platforms": ["agentos-x-desktop", "agentos-x-server"]
  },
  "vendor": {
    "name": "Example Inc.",
    "contact": "dev@example.com"
  },
  "features": [
    {
      "feature_id": "export.png",
      "title": "导出 PNG",
      "description": "将当前文档导出为 PNG 文件",
      "human_path": "文件 → 导出 → PNG",
      "commands": ["example.editor.export_png"],
      "side_effects": ["write_fs"],
      "sensitivity": "operator"
    }
  ],
  "uncovered_features": [],
  "commands": [
    {
      "id": "example.editor.export_png",
      "implementation": "cli",
      "input_schema": { "type": "object", "required": ["path"] },
      "output_schema": { "type": "object", "required": ["path"] },
      "errors": ["not_found", "permission_denied"]
    }
  ],
  "parity_tasks": [
    {
      "id": "pt-export-png",
      "feature_ids": ["export.png"],
      "human_steps": ["打开样例工程", "文件→导出→PNG", "保存到 /tmp/out.png"],
      "agent_commands": [
        { "id": "example.editor.export_png", "args": { "path": "/tmp/out.png" } }
      ],
      "expect": { "file_exists": "/tmp/out.png" }
    }
  ]
}
```

**Full**：`uncovered_features` 必须为空，且 `features` 覆盖软件人对等功能全集。  
**Partial**：`uncovered_features` 非空且诚实。

---

## 6. 验收与挂牌

### 6.1 适配方自检

1. 功能清单全量（或 Partial 明示未覆盖）。  
2. 每条功能可命令到达。  
3. Parity Tasks 双路径执行通过。  
4. ui-drive 命令均已标注。  
5. 安全字段与审计钩子在目标宿主上可观测。

### 6.2 挂牌方（平台/生态目录）

1. 校验清单 schema 与等级自洽。  
2. 抽检 Parity Tasks（Full 抽检比例由挂牌政策另文规定）。  
3. 违规（静默缩水、伪 native、权限后门）→ 降级或摘牌。

### 6.3 完成定义（DoD）

下列全部满足，方可称该软件适配包 **AHCP Full**：

- [ ] `ahcp.surface` 声明软件内**所有**人对等功能  
- [ ] 每一功能有命令面路径  
- [ ] Parity Tasks 通过  
- [ ] 依赖在目标 OS/运行时可真实执行（非仅源码存在）  
- [ ] 安全/审计字段齐全  
- [ ] 无未标注的 ui-drive  

---

## 7. 与 AgentOS X 运行时的关系

| 运行时资产 | 在 AHCP 中的角色 |
|---|---|
| Capability Registry / 富描述 | 命令与功能的发现、检索、权限元数据 |
| Builtin tools（如 `browser.*`、`file.*`） | 可作为命令面实现或宿主原语 |
| `office.*` dispatch | 业务软件 AHCP 样板（人对业务动作 ↔ agent 命令） |
| `package.*` / `app.*` | **安装与启动**入口；单独安装/启动**不等于**该应用已 AHCP Full |
| MCP 绑定 | Command 的一种合法传输/适配层，非唯一强制 |
| projection / 审批 | 落实 S3 高敏确认与人机接力 |

**纪律：** 宿主应消费 AHCP 清单挂载能力，而不是为每个应用私造互不兼容的「专用协议」。

---

## 8. 非目标

本标准**不**规定：

- GUI 视觉设计或必须保留人类桌面  
- 必须使用某一编程语言或必须 MCP-only  
- 必须由 AgentNet 实现全部生态软件  
- 商业定价与计费模型（可另文）  
- 多 agent 调度与职能角色模型（上层设计，不替代 AHCP）

---

## 9. 版本与兼容

- 本文版本号：`ahcp_version` 字段与本文 § 表头一致。  
- 小版本（0.1.x）：澄清与示例，不破坏已有合规包。  
- 大版本（0.x→1.0 或 1→2）：可要求字段升级；挂牌方须公告迁移窗。

---

## 10. 变更记录

| 日期 | 版本 | 说明 |
|---|---|---|
| 2026-07-11 | 0.1.0 | 初定：公理「功能对等、接口换元」；命令面；软件内全部功能声明；ui-drive 过渡允许且强制标注；Full/Partial/Experimental；开放生态 |
| 2026-07-11 | **1.0.0** | 正式协议稿 `AHCP_PROTOCOL_v1.0.md`；参考样板桌面 Chromium/Chrome；公开 docs 站 `#ahcp` + `/ahcp/v1/*.json` |
| 2026-07-11 | **1.0.0-r1** | 纠正样板：禁止用 headless 子集冒充 Full；Chrome 按完整产品声明 78 功能，badge=partial，未实现进 uncovered |

---

## 11. 拍板记录（kent · 2026-07-11）

1. **标准名**：AHCP。  
2. **公理**：人能用到什么地步，agent 就能用到什么地步；人键鼠，agent 命令。  
3. **范围**：适配须**声明软件内所有功能**；Full = 全集对等。  
4. **实现**：推荐原生命令面；**ui-drive 作过渡默认允许**，必须标注 `implementation=ui-drive`。  
5. **开放**：标准对外开放，生态参与适配；平台不包办全部软件。
