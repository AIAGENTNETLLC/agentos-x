//! 能力注册表 + 富能力描述（B3/B4 脊柱·胜任链路基础）。
//!
//! 设计文档 §4.1：能力描述不是函数签名，是「说明书/技能卡」——干什么/何时用/前置/工作流/
//! 示例/失败模式/成本/权限/适用职能。职能 agent 的选工具 LLM 读这些来选+排序（构建标准：
//! 用记忆+知识+权重构提示词）。
//!
//! 替代现状半成品 `tool.search`（`tool_executor.rs` 仅按 query 子串匹配**硬编码工具名清单**）——
//! 这里按富字段检索并排序，且支持「职能 → 能力包」（设计文档 §4.3）。
//!
//! 收口承诺：能力来源不限（office dispatch / MCP / CLI / API…见 [`CapabilitySource`]），
//! 统一登记进本表，由职能 agent 检索消费。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent_function::AgentFunction;

/// 把字符串规范化为 id 安全片段（小写·非字母数字→下划线·折叠·去首尾下划线）。
fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut prev_us = false;
    for ch in s.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_us = false;
        } else if !prev_us {
            out.push('_');
            prev_us = true;
        }
    }
    out.trim_matches('_').to_string()
}

/// B3 暴露层核心：把一个 MCP server 的 `tools/list` 结果转成能力描述。
///
/// 任何 MCP server 的工具经此自动变成注册表里的统一能力（设计文档 §2「统一契约 MCP」）。
/// `tools_list_result` = MCP `tools/list` 响应（含 `tools` 数组·每项 `{name, description, inputSchema}`）。
/// 外部工具默认 [`CapabilityPermission::Operator`]（执行类·过 operator 门·保守安全·后续按工具
/// annotation 细化为 Low/Approval）。id = `mcp.<server>.<tool>`。
pub fn mcp_tools_to_capabilities(
    server_name: &str,
    tools_list_result: &Value,
) -> Vec<CapabilityDescriptor> {
    let tools = tools_list_result
        .get("tools")
        .and_then(|t| t.as_array())
        .cloned()
        .or_else(|| tools_list_result.as_array().cloned())
        .unwrap_or_default();
    let server_slug = slug(server_name);
    tools
        .iter()
        .filter_map(|t| {
            let name = t.get("name")?.as_str()?.trim().to_string();
            if name.is_empty() {
                return None;
            }
            let desc = t
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let id = format!("mcp.{}.{}", server_slug, slug(&name));
            let summary = if desc.is_empty() {
                format!("MCP 工具 {}", name)
            } else {
                desc.clone()
            };
            let mut d = CapabilityDescriptor::new(
                &id,
                &name,
                &summary,
                CapabilitySource::Mcp,
                CapabilityPermission::Operator,
            );
            d.when_to_use = desc;
            d.keywords = vec![server_name.to_string(), name];
            Some(d)
        })
        .collect()
}

/// 推断 builtin 工具的权限级别（注册表元数据·运行时真门仍在 `agentx_soul::security`）。
fn infer_builtin_permission(name: &str) -> CapabilityPermission {
    if agentx_soul::security::tool_requires_approval(name) {
        return CapabilityPermission::Approval;
    }
    // 写/执行/对外类标记 → Operator；其余读类 → Low。
    const OPERATOR_MARKERS: &[&str] = &[
        "edit", "write", "exec", "powershell", "restart", "delete", "create", "update", "stop",
        "navigate", "click", "type", "evaluate", "set", "send", "broadcast", "trigger", "invoke",
        "cron", "remove", "shell", "repl", "worktree",
    ];
    let lc = name.to_ascii_lowercase();
    if OPERATOR_MARKERS.iter().any(|m| lc.contains(m)) {
        CapabilityPermission::Operator
    } else {
        CapabilityPermission::Low
    }
}

/// B4：把 agent 的 builtin 工具目录（name, description）转成能力描述（source=Builtin）。
/// 目录单一源 = `ConversationAutonomyEngine::allowed_tool_names`（防漂移）·权限按 security 分类。
pub fn builtin_capabilities_from_catalog(catalog: &[(&str, &str)]) -> Vec<CapabilityDescriptor> {
    catalog
        .iter()
        .map(|(name, desc)| {
            let mut d = CapabilityDescriptor::new(
                name,
                name,
                desc,
                CapabilitySource::Builtin,
                infer_builtin_permission(name),
            );
            d.when_to_use = desc.to_string();
            d
        })
        .collect()
}

/// B5：把一条自提取的复合技能转成能力描述（source=Skill），让职能 agent 能**检索发现**
/// 自己从成功经验学到的技能（闭合「学习→技能→可发现」回路）。
///
/// 取原语（与 [`mcp_tools_to_capabilities`]/[`builtin_capabilities_from_catalog`] 同范式·不耦合
/// agent_skill 类型）：`skill_id`/`name`/`summary`(技能描述)/`keywords`(触发词)。draft 技能尚未经
/// 复用验证 → [`CapabilityPermission::Operator`]（过 operator 门·避免未验证技能被直执）。
pub fn skill_to_capability(
    skill_id: &str,
    name: &str,
    summary: &str,
    keywords: &[String],
) -> CapabilityDescriptor {
    let mut d = CapabilityDescriptor::new(
        skill_id,
        name,
        summary,
        CapabilitySource::Skill,
        CapabilityPermission::Operator,
    );
    d.when_to_use = summary.to_string();
    d.keywords = keywords.to_vec();
    d
}

/// 外部工具声明（operator 在 `tools/external_tools.json` 声明 API/CLI 类外部工具）。
///
/// B3 适配器矩阵的**声明半边**：把声明转成可发现能力（让职能 agent 检索到 ffmpeg 剪辑 /
/// 图片生成 API 等外部工具）。**执行半边**（真调 HTTP API / spawn CLI）= 适配器运行时·按
/// `source` 分发·偏集成/真机，不在此。
#[derive(Debug, Clone, Deserialize)]
pub struct ExternalToolSpec {
    /// 稳定能力 id（如 `ffmpeg.clip`、`imagegen.create`）。
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub summary: String,
    /// 形态：`api` / `cli`（其余按 api 兜底）。
    #[serde(default)]
    pub source: String,
    /// 权限：`low` / `operator` / `approval`（默认 operator·外部工具保守）。
    #[serde(default)]
    pub permission: String,
    /// 适用职能 code（空=通用·对所有职能可见）。
    #[serde(default)]
    pub functions: Vec<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub when_to_use: String,
}

fn external_source(s: &str) -> CapabilitySource {
    match s.trim().to_ascii_lowercase().as_str() {
        "cli" => CapabilitySource::Cli,
        "mcp" => CapabilitySource::Mcp,
        _ => CapabilitySource::Api, // api 兜底
    }
}

fn external_permission(s: &str) -> CapabilityPermission {
    match s.trim().to_ascii_lowercase().as_str() {
        "low" => CapabilityPermission::Low,
        "approval" => CapabilityPermission::Approval,
        _ => CapabilityPermission::Operator, // 外部工具默认 operator
    }
}

/// B3：解析 `external_tools.json` → 能力描述（声明半边·operator 声明的外部工具变可检索发现）。
/// 非法 JSON / 非数组 / 空 id 跳过·不崩。
pub fn external_tools_to_capabilities(json: &str) -> Vec<CapabilityDescriptor> {
    let specs: Vec<ExternalToolSpec> = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    specs
        .into_iter()
        .filter_map(|s| {
            let id = s.id.trim().to_string();
            if id.is_empty() {
                return None;
            }
            let name = if s.name.trim().is_empty() {
                id.clone()
            } else {
                s.name.trim().to_string()
            };
            let summary = if s.summary.trim().is_empty() {
                name.clone()
            } else {
                s.summary.trim().to_string()
            };
            let mut d = CapabilityDescriptor::new(
                &id,
                &name,
                &summary,
                external_source(&s.source),
                external_permission(&s.permission),
            );
            d.functions = s
                .functions
                .iter()
                .map(|f| AgentFunction::from_str_ci(f))
                .collect();
            d.keywords = s.keywords;
            d.when_to_use = if s.when_to_use.trim().is_empty() {
                summary
            } else {
                s.when_to_use.trim().to_string()
            };
            Some(d)
        })
        .collect()
}

/// 能力来源形态（决定适配器·见设计文档 §2 适配器矩阵）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilitySource {
    /// 我们的办公套件 dispatch 能力（office-*）。
    Office,
    /// 外部 MCP server 工具。
    Mcp,
    /// 包装 HTTP API 的适配器（图片生成/语音转文字/PPT…）。
    Api,
    /// 包装 CLI 的适配器（代码开发/ffmpeg 剪辑/编剧…）。
    Cli,
    /// agent 运行时内建工具（file.*/web.*/browser.*…）。
    Builtin,
    /// 从成功经验自动提取的可复用复合技能（learning_loop·draft 可进化可回流）。
    Skill,
}

/// 能力权限/风险级别（决定是否过审批门·设计文档 §4.6）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityPermission {
    /// 低风险·读类·直执。
    Low,
    /// 需 operator 放行（写/执行/对外）。
    Operator,
    /// 高危·必过人工审批（开票/红冲/付款…）。
    Approval,
}

/// 富能力描述（说明书/技能卡）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityDescriptor {
    /// 稳定能力 id（如 `office.ledger.record`、`ext.stt.transcribe`）。
    pub id: String,
    /// 人类可读名。
    pub name: String,
    /// 干什么（一句话）。
    pub summary: String,
    /// 何时用。
    #[serde(default)]
    pub when_to_use: String,
    /// 前置条件。
    #[serde(default)]
    pub preconditions: Vec<String>,
    /// 典型工作流（步骤）。
    #[serde(default)]
    pub workflow: Vec<String>,
    /// 示例。
    #[serde(default)]
    pub examples: Vec<String>,
    /// 失败模式。
    #[serde(default)]
    pub failure_modes: Vec<String>,
    /// 成本提示。
    #[serde(default)]
    pub cost_hint: String,
    /// 来源形态。
    pub source: CapabilitySource,
    /// 适用职能（空=通用·所有职能可见）。用于「职能 → 能力包」。
    #[serde(default)]
    pub functions: Vec<AgentFunction>,
    /// 权限/风险级别。
    pub permission: CapabilityPermission,
    /// 检索关键词（补充 name/summary 之外的同义/领域词）。
    #[serde(default)]
    pub keywords: Vec<String>,
}

impl CapabilityDescriptor {
    /// 最小构造（必填项）·其余 builder 式补。
    pub fn new(
        id: &str,
        name: &str,
        summary: &str,
        source: CapabilitySource,
        permission: CapabilityPermission,
    ) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            summary: summary.to_string(),
            when_to_use: String::new(),
            preconditions: Vec::new(),
            workflow: Vec::new(),
            examples: Vec::new(),
            failure_modes: Vec::new(),
            cost_hint: String::new(),
            source,
            functions: Vec::new(),
            permission,
            keywords: Vec::new(),
        }
    }

    pub fn with_functions(mut self, functions: Vec<AgentFunction>) -> Self {
        self.functions = functions;
        self
    }

    pub fn with_keywords(mut self, keywords: &[&str]) -> Self {
        self.keywords = keywords.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn with_when_to_use(mut self, when: &str) -> Self {
        self.when_to_use = when.to_string();
        self
    }

    /// 该能力是否对某职能可见（functions 空=通用·所有职能可见）。
    pub fn visible_to(&self, function: &AgentFunction) -> bool {
        self.functions.is_empty() || self.functions.contains(function)
    }

    /// 计算 query 与本能力的匹配分（0=不匹配·越大越相关·用于检索排序）。
    /// 大小写不敏感子串匹配·不同字段权重不同（name/summary/keywords 高于工作流/示例）。
    fn match_score(&self, query_lc: &str) -> u32 {
        if query_lc.is_empty() {
            return 0;
        }
        let mut score = 0u32;
        let hit = |hay: &str| hay.to_ascii_lowercase().contains(query_lc);
        if hit(&self.id) {
            score += 5;
        }
        if hit(&self.name) {
            score += 4;
        }
        if hit(&self.summary) {
            score += 3;
        }
        if self.keywords.iter().any(|k| hit(k)) {
            score += 3;
        }
        if hit(&self.when_to_use) {
            score += 2;
        }
        if self.workflow.iter().any(|w| hit(w)) || self.examples.iter().any(|e| hit(e)) {
            score += 1;
        }
        score
    }
}

/// 能力注册表：统一登记 + 发现（检索 / 职能能力包）。
#[derive(Debug, Default)]
pub struct CapabilityRegistry {
    caps: BTreeMap<String, CapabilityDescriptor>,
}

impl CapabilityRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记能力（同 id 覆盖·返回是否为新增）。
    pub fn register(&mut self, desc: CapabilityDescriptor) -> bool {
        self.caps.insert(desc.id.clone(), desc).is_none()
    }

    pub fn get(&self, id: &str) -> Option<&CapabilityDescriptor> {
        self.caps.get(id)
    }

    pub fn len(&self) -> usize {
        self.caps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.caps.is_empty()
    }

    /// 全部能力（确定顺序）。
    pub fn list(&self) -> Vec<&CapabilityDescriptor> {
        self.caps.values().collect()
    }

    /// 按 query 检索·按匹配分降序（同分按 id 稳定）·返回命中能力。
    /// 这是职能 agent「按任务检索相关能力」（设计文档 §4.4）的当前实现（语义/向量检索后续替）。
    pub fn search(&self, query: &str) -> Vec<&CapabilityDescriptor> {
        let q = query.trim().to_ascii_lowercase();
        let mut scored: Vec<(u32, &CapabilityDescriptor)> = self
            .caps
            .values()
            .map(|c| (c.match_score(&q), c))
            .filter(|(s, _)| *s > 0)
            .collect();
        // 分数降序·同分 id 升序（BTreeMap 已 id 序·稳定排序保持）。
        scored.sort_by(|a, b| b.0.cmp(&a.0));
        scored.into_iter().map(|(_, c)| c).collect()
    }

    /// 某职能的能力包（设计文档 §4.3：每个职能精选能力子集·别让 agent 面对全量）。
    pub fn for_function(&self, function: &AgentFunction) -> Vec<&CapabilityDescriptor> {
        self.caps
            .values()
            .filter(|c| c.visible_to(function))
            .collect()
    }

    /// 把一个 MCP server 的 `tools/list` 结果登记进表（B3：外部 MCP 工具自动入表）。返回登记数。
    pub fn register_mcp_tools(&mut self, server_name: &str, tools_list_result: &Value) -> usize {
        let caps = mcp_tools_to_capabilities(server_name, tools_list_result);
        let n = caps.len();
        for c in caps {
            self.register(c);
        }
        n
    }

    /// 把 agent 的 builtin 工具目录登记进表（B4：内建工具也进统一注册表）。返回登记数。
    pub fn register_builtin(&mut self, catalog: &[(&str, &str)]) -> usize {
        let caps = builtin_capabilities_from_catalog(catalog);
        let n = caps.len();
        for c in caps {
            self.register(c);
        }
        n
    }

    /// 把 operator 声明的外部工具登记进表（B3 适配器矩阵声明半边·API/CLI 类）。返回登记数。
    pub fn register_external_tools(&mut self, json: &str) -> usize {
        let caps = external_tools_to_capabilities(json);
        let n = caps.len();
        for c in caps {
            self.register(c);
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed() -> CapabilityRegistry {
        let mut r = CapabilityRegistry::new();
        r.register(
            CapabilityDescriptor::new(
                "office.ledger.record",
                "记一笔账",
                "向总账记录一笔收支凭证",
                CapabilitySource::Office,
                CapabilityPermission::Operator,
            )
            .with_functions(vec![AgentFunction::Finance])
            .with_keywords(&["记账", "凭证", "ledger"]),
        );
        r.register(
            CapabilityDescriptor::new(
                "office.fapiao.issue",
                "开发票",
                "为订单开具增值税发票",
                CapabilitySource::Office,
                CapabilityPermission::Approval,
            )
            .with_functions(vec![AgentFunction::Finance])
            .with_keywords(&["发票", "开票"]),
        );
        r.register(
            CapabilityDescriptor::new(
                "ext.stt.transcribe",
                "语音转文字",
                "把音频转写为文本",
                CapabilitySource::Api,
                CapabilityPermission::Low,
            )
            .with_keywords(&["转写", "字幕", "stt"]),
        ); // functions 空 = 通用
        r
    }

    #[test]
    fn register_and_get() {
        let r = seed();
        assert_eq!(r.len(), 3);
        assert_eq!(r.get("office.ledger.record").unwrap().name, "记一笔账");
        assert!(r.get("nope").is_none());
    }

    #[test]
    fn search_ranks_by_relevance() {
        let r = seed();
        let hits = r.search("发票");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "office.fapiao.issue");
        // 关键词命中
        let stt = r.search("字幕");
        assert_eq!(stt.len(), 1);
        assert_eq!(stt[0].id, "ext.stt.transcribe");
        // 无命中
        assert!(r.search("区块链").is_empty());
    }

    #[test]
    fn function_bundle_includes_scoped_and_general() {
        let r = seed();
        let finance = r.for_function(&AgentFunction::Finance);
        // 财务可见：两个 office.* (functions=Finance) + 通用 stt (functions 空)
        let ids: Vec<&str> = finance.iter().map(|c| c.id.as_str()).collect();
        assert!(ids.contains(&"office.ledger.record"));
        assert!(ids.contains(&"office.fapiao.issue"));
        assert!(ids.contains(&"ext.stt.transcribe")); // 通用对所有职能可见
        // 客服只看到通用的 stt（两个 office.* 限财务）
        let cs = r.for_function(&AgentFunction::CustomerService);
        let cs_ids: Vec<&str> = cs.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(cs_ids, vec!["ext.stt.transcribe"]);
    }

    #[test]
    fn approval_permission_carried() {
        let r = seed();
        assert_eq!(
            r.get("office.fapiao.issue").unwrap().permission,
            CapabilityPermission::Approval
        );
    }

    #[test]
    fn mcp_tools_become_capabilities() {
        let tools_list = serde_json::json!({
            "tools": [
                {"name": "transcribe_audio", "description": "把音频文件转写为带时间戳的文本"},
                {"name": "detect_language", "description": "检测音频语言"},
                {"name": "", "description": "空名应被跳过"}
            ]
        });
        let caps = mcp_tools_to_capabilities("speech-kit", &tools_list);
        assert_eq!(caps.len(), 2); // 空名跳过
        assert_eq!(caps[0].id, "mcp.speech_kit.transcribe_audio");
        assert_eq!(caps[0].source, CapabilitySource::Mcp);
        assert_eq!(caps[0].permission, CapabilityPermission::Operator);
        assert_eq!(caps[0].summary, "把音频文件转写为带时间戳的文本");

        // 登记进表 + 可检索
        let mut r = CapabilityRegistry::new();
        assert_eq!(r.register_mcp_tools("speech-kit", &tools_list), 2);
        let hits = r.search("转写");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "mcp.speech_kit.transcribe_audio");
    }

    #[test]
    fn mcp_bare_array_and_missing_desc_tolerated() {
        let bare = serde_json::json!([{"name": "do_x"}]);
        let caps = mcp_tools_to_capabilities("srv", &bare);
        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].id, "mcp.srv.do_x");
        assert_eq!(caps[0].summary, "MCP 工具 do_x"); // 无 description 兜底
        // 非法输入不 panic
        assert!(mcp_tools_to_capabilities("s", &serde_json::json!({})).is_empty());
    }

    #[test]
    fn builtin_seed_classifies_permission() {
        let cat = [
            ("web.search", "搜索网页返回结果"),
            ("file.edit", "编辑文件"),
            ("shell.exec", "执行 shell 命令"),
            ("file.read", "读文件"),
        ];
        let caps = builtin_capabilities_from_catalog(&cat);
        assert_eq!(caps.len(), 4);
        let find = |id: &str| caps.iter().find(|c| c.id == id).unwrap();
        assert_eq!(find("web.search").source, CapabilitySource::Builtin);
        assert_eq!(find("web.search").permission, CapabilityPermission::Low); // 读类
        assert_eq!(find("file.read").permission, CapabilityPermission::Low);
        assert_ne!(find("file.edit").permission, CapabilityPermission::Low); // 写类
        assert_ne!(find("shell.exec").permission, CapabilityPermission::Low); // 执行类
        // 登记可检索
        let mut r = CapabilityRegistry::new();
        assert_eq!(r.register_builtin(&cat), 4);
        assert_eq!(r.search("网页").len(), 1);
    }

    #[test]
    fn descriptor_serde_roundtrip() {
        let d = CapabilityDescriptor::new(
            "x.y",
            "n",
            "s",
            CapabilitySource::Cli,
            CapabilityPermission::Low,
        )
        .with_when_to_use("当需要 X 时");
        let j = serde_json::to_string(&d).unwrap();
        let back: CapabilityDescriptor = serde_json::from_str(&j).unwrap();
        assert_eq!(back.id, "x.y");
        assert_eq!(back.when_to_use, "当需要 X 时");
        assert_eq!(back.source, CapabilitySource::Cli);
    }

    #[test]
    fn extracted_skill_becomes_discoverable_capability() {
        let d = skill_to_capability(
            "skill-abc123",
            "auto-skill::task-a",
            "从 task-a 的成功执行自动抽取的 2 步可复用序列",
            &["记账".to_string(), "凭证".to_string()],
        );
        assert_eq!(d.source, CapabilitySource::Skill);
        assert_eq!(d.permission, CapabilityPermission::Operator); // draft 过 operator 门
        // 登记进表 + 可检索（职能 agent 发现自学技能）。
        let mut r = CapabilityRegistry::new();
        assert!(r.register(d));
        let hits = r.search("凭证");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "skill-abc123");
        // skill 无 functions 限定 → 通用对所有职能可见。
        assert!(!r.for_function(&AgentFunction::CustomerService).is_empty());
    }

    #[test]
    fn external_tools_declared_become_discoverable() {
        let json = r#"[
            {"id":"ffmpeg.clip","name":"视频剪辑","summary":"用 ffmpeg 裁剪转码视频","source":"cli","permission":"operator","functions":["marketing"],"keywords":["剪辑","转码","视频"]},
            {"id":"imagegen.create","name":"图片生成","summary":"调用图片生成 API 出图","source":"api","keywords":["图片","生成","配图"]},
            {"id":"  ","name":"空 id 跳过"}
        ]"#;
        let caps = external_tools_to_capabilities(json);
        assert_eq!(caps.len(), 2, "空 id 跳过");
        let ffmpeg = caps.iter().find(|c| c.id == "ffmpeg.clip").unwrap();
        assert_eq!(ffmpeg.source, CapabilitySource::Cli);
        assert_eq!(ffmpeg.permission, CapabilityPermission::Operator);
        assert!(ffmpeg.functions.contains(&AgentFunction::Marketing));
        let imagegen = caps.iter().find(|c| c.id == "imagegen.create").unwrap();
        assert_eq!(imagegen.source, CapabilitySource::Api);
        assert_eq!(imagegen.permission, CapabilityPermission::Operator); // 默认 operator
        // 登记 + 检索
        let mut r = CapabilityRegistry::new();
        assert_eq!(r.register_external_tools(json), 2);
        let hits = r.search("配图");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "imagegen.create");
        // 营销职能看到 ffmpeg（限营销）+ imagegen（通用）；客服只看到通用 imagegen。
        let mkt: Vec<&str> = r
            .for_function(&AgentFunction::Marketing)
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert!(mkt.contains(&"ffmpeg.clip"));
        assert!(mkt.contains(&"imagegen.create"));
        let cs: Vec<&str> = r
            .for_function(&AgentFunction::CustomerService)
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert!(!cs.contains(&"ffmpeg.clip"), "ffmpeg 限营销·客服不可见");
        assert!(cs.contains(&"imagegen.create"), "imagegen 通用·客服可见");
    }

    #[test]
    fn external_tools_invalid_json_tolerated() {
        assert!(external_tools_to_capabilities("not json").is_empty());
        assert!(external_tools_to_capabilities("{}").is_empty()); // 非数组
        assert!(external_tools_to_capabilities("[]").is_empty());
    }
}
