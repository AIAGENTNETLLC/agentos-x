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

// ─── D-4：技能向量检索抽象 ───────────────────────────────────────────────────
//
// 让 CapabilityRegistry 不直接硬依赖 PgMemoryBackend·生产注入 PgMemoryBackend·
// 测试注入 mock·二者实现同一 trait。返回 (skill_id, score, entity_json)·
// score = 1 - cosine_distance（0~1·越大越相似）。

/// D-4：技能向量检索抽象（让 [`CapabilityRegistry::search_with_embedding`] 可测）。
///
/// 生产实现 = [`crate::pg_embedded::PgMemoryBackend`]（走 pgvector HNSW ANN）；
/// 测试实现 = mock（返回预设结果）。trait 把 pg 依赖隔离在调用方·capability_registry
/// 本身不直接 depend on pg_embedded 的 SQL 细节。
#[async_trait::async_trait]
pub trait SkillVectorSearch: Sync {
    /// 按 embedding 检索 top-k 相似 skill·返回 (skill_id, score, entity_json)。
    ///
    /// 实现约定：
    /// - 空 embedding → 返回空 vec（不 panic）；
    /// - 内部错误（pg 不可达 / SQL 失败）→ 返回空 vec（不 Err·让调用方降级子串检索）；
    /// - score = 1 - cosine_distance（pgvector `<=>` 的 1-距离）·范围 0~1。
    async fn search_by_vector(
        &self,
        query_embedding: &[f32],
        k: i64,
    ) -> Vec<(String, f64, String)>;
}

/// PgMemoryBackend 实现 SkillVectorSearch（生产路径·把 PgBackendError 静默为空 vec）。
#[async_trait::async_trait]
impl SkillVectorSearch for crate::pg_embedded::PgMemoryBackend {
    async fn search_by_vector(
        &self,
        query_embedding: &[f32],
        k: i64,
    ) -> Vec<(String, f64, String)> {
        self.search_skills_by_vector(query_embedding, k)
            .await
            .unwrap_or_default()
    }
}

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
            // C-3：MCP 工具按 id/name 推断适用职能（无匹配→通用·所有职能可见）。
            d.functions = infer_functions_from_name(&id);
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
/// C-3：按工具名前缀推断适用职能（office.finance.*→Finance 等·无匹配→通用）。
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
            d.functions = infer_functions_from_name(name);
            d
        })
        .collect()
}

/// C-3：按能力名前缀推断适用职能（builtin/MCP/外部工具无显式 functions 时兜底）。
///
/// 前缀表对齐 office 命名约定：`office.finance.*`→Finance、`office.customerservice.*`→
/// CustomerService、`office.hr.*`→Recruiting、`office.operations.*`→Operations、
/// `office.marketing.*`→Marketing、`office.admin.*`→Administration。无匹配→空 vec（=通用·
/// 所有职能可见）。
pub fn infer_functions_from_name(name: &str) -> Vec<AgentFunction> {
    use AgentFunction::*;
    let lc = name.to_ascii_lowercase();
    // 用 contains 而非前缀匹配：MCP/外部工具 id 可能带 server 前缀（mcp.finance.*）。
    if lc.contains("finance") || lc.contains("ledger") || lc.contains("accounting") {
        vec![Finance]
    } else if lc.contains("customerservice") || lc.contains("customer_service") || lc.contains("customer.service") || lc.contains("support") {
        vec![CustomerService]
    } else if lc.contains("hr") || lc.contains("recruit") || lc.contains("payroll") {
        vec![Recruiting]
    } else if lc.contains("operations") || lc.contains("ops") || lc.contains("devops") {
        vec![Operations]
    } else if lc.contains("marketing") || lc.contains("campaign") || lc.contains("growth") {
        vec![Marketing]
    } else if lc.contains("admin") {
        vec![Administration]
    } else {
        Vec::new() // 空=通用·所有职能可见
    }
}

/// B5：把一条自提取的复合技能转成能力描述（source=Skill），让职能 agent 能**检索发现**
/// 自己从成功经验学到的技能（闭合「学习→技能→可发现」回路）。
///
/// 取原语（与 [`mcp_tools_to_capabilities`]/[`builtin_capabilities_from_catalog`] 同范式·不耦合
/// agent_skill 类型）：`skill_id`/`name`/`summary`(技能描述)/`keywords`(触发词)/`functions`
/// （适用职能·空=通用）。draft 技能尚未经复用验证 → [`CapabilityPermission::Operator`]（过
/// operator 门·避免未验证技能被直执）。
pub fn skill_to_capability(
    skill_id: &str,
    name: &str,
    summary: &str,
    keywords: &[String],
    functions: &[AgentFunction],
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
    d.functions = functions.to_vec();
    d
}

/// D-4：从 pg `skill_embeddings.entity_json` 反序列化 SkillEntity → 构建 CapabilityDescriptor。
///
/// 反序列化失败（pg 存了脏数据 / schema 漂移）时用 skill_id 兜底构建最小 descriptor·不崩·
/// 让检索继续返回其余命中。
fn build_capability_from_skill_json(skill_id: &str, entity_json: &str) -> CapabilityDescriptor {
    match serde_json::from_str::<agent_skill::SkillEntity>(entity_json) {
        Ok(skill) => {
            let functions = infer_functions_from_name(&skill.name);
            skill_to_capability(
                &skill.skill_id,
                &skill.name,
                &skill.description,
                &skill.index.trigger_keywords,
                &functions,
            )
        }
        Err(_) => {
            // 脏数据兜底：用 skill_id 作 id/name/summary·标记 Skill source·operator 权限。
            // 保留在结果中让调用方知道有命中·但能力描述退化（无 keywords/functions）。
            tracing::warn!(
                "[d4] skill_id={skill_id} entity_json 反序列化失败·用 skill_id 兜底构建 descriptor"
            );
            CapabilityDescriptor::new(
                skill_id,
                skill_id,
                skill_id,
                CapabilitySource::Skill,
                CapabilityPermission::Operator,
            )
        }
    }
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

    /// D-8：按 query 检索 + 按当前 agent 职能过滤。
    ///
    /// Finance agent 不见 CustomerService skill（`functions` 空的通用能力对所有职能可见·
    /// `functions` 非空的只对列出的职能可见·[`CapabilityDescriptor::visible_to`]）。
    ///
    /// 先按 `visible_to(function)` 过滤·再按 `match_score` 排序·返回命中能力。
    /// 这闭合了「职能 → 能力包 → 检索」回路：职能 agent 只能检索到自己职能范围内的能力。
    pub fn search_for_function(
        &self,
        query: &str,
        function: &AgentFunction,
    ) -> Vec<&CapabilityDescriptor> {
        let q = query.trim().to_ascii_lowercase();
        let mut scored: Vec<(u32, &CapabilityDescriptor)> = self
            .caps
            .values()
            .filter(|c| c.visible_to(function))
            .map(|c| (c.match_score(&q), c))
            .filter(|(s, _)| *s > 0)
            .collect();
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

    /// D-4：向量化检索——按 query embedding 在 pg `skill_embeddings` 表中找 top-k 相似 skill，
    /// 反序列化为 [`CapabilityDescriptor`]，合并子串检索结果，按职能过滤，去重返回。
    ///
    /// 闭合缺口 5 的「检索能力」环节：原 [`search`](Self::search)/[`search_for_function`]
    /// 只做子串匹配·查不到近义表述（如「记账」搜不到「ledger 凭证录入」）。本方法走 pgvector
    /// ANN 语义检索·把 embedding 相似度 > 0.3 的 skill 反序列化为能力描述·与子串结果合并去重。
    ///
    /// # 参数
    /// - `query`：原始查询文本（同时用于子串 fallback 合并）；
    /// - `query_embedding`：query 的 embedding 向量（384 维·与 D-2 OnnxEmbeddingProvider 对齐）；
    ///   空切片 → 跳过向量检索·纯子串 fallback；
    /// - `vector_search`：向量检索后端（生产 = [`PgMemoryBackend`](crate::pg_embedded::PgMemoryBackend)·测试 = mock）；
    /// - `function`：当前 agent 职能（按 [`CapabilityDescriptor::visible_to`] 过滤·Finance skill 不对 CS 可见）。
    ///
    /// # 流程
    /// 1. `vector_search.search_by_vector(query_embedding, 10)` → `Vec<(skill_id, score, entity_json)>`；
    /// 2. 过滤 `score > 0.3` 阈值（低相似度不返回·避免噪声）；
    /// 3. 反序列化 `entity_json` 为 `SkillEntity` → [`skill_to_capability`] 构建 descriptor
    ///    （反序列化失败用 skill_id 兜底·不崩）；
    /// 4. 按 `visible_to(function)` 过滤（职能隔离）；
    /// 5. 合并 [`search_for_function`] 子串结果（向量命中在前·子串命中在后·按 id 去重）。
    ///
    /// # 降级
    /// - pg 不可达 / SQL 失败 → `search_by_vector` 返回空 vec → 纯子串检索（fallback）；
    /// - 空 embedding → 跳过向量检索·纯子串；
    /// - 反序列化失败的脏数据 → 用 skill_id 兜底构建最小 descriptor·不崩。
    ///
    /// # 返回
    /// `Vec<CapabilityDescriptor>`（owned·因为向量命中是新构建的·子串命中 clone 出来）。
    /// 向量命中在前（按 score 降序·由 SQL ORDER BY 保证）·子串命中在后（按 match_score 降序）。
    pub async fn search_with_embedding<S: SkillVectorSearch>(
        &self,
        query: &str,
        query_embedding: &[f32],
        vector_search: &S,
        function: &AgentFunction,
    ) -> Vec<CapabilityDescriptor> {
        let mut result: Vec<CapabilityDescriptor> = Vec::new();
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();

        // 1-4. 向量检索（embedding 非空时）
        if !query_embedding.is_empty() {
            let vector_hits = vector_search.search_by_vector(query_embedding, 10).await;
            for (skill_id, score, entity_json) in vector_hits {
                // 2. 阈值过滤
                if score <= 0.3 {
                    continue;
                }
                // 3. 反序列化 entity_json 为 SkillEntity → 构建 descriptor
                let desc = build_capability_from_skill_json(&skill_id, &entity_json);
                // 4. 职能过滤
                if !desc.visible_to(function) {
                    continue;
                }
                seen_ids.insert(desc.id.clone());
                result.push(desc);
            }
        }

        // 5. 合并子串检索结果（向量结果优先·按 id 去重）
        for cap in self.search_for_function(query, function) {
            if !seen_ids.contains(&cap.id) {
                seen_ids.insert(cap.id.clone());
                result.push(cap.clone());
            }
        }

        result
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
            &[], // 无 functions 限定 → 通用·所有职能可见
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
    fn c3_infer_functions_from_name_prefixes() {
        // C-3：按能力名前缀推断适用职能。
        assert_eq!(
            infer_functions_from_name("office.finance.ledger"),
            vec![AgentFunction::Finance]
        );
        assert_eq!(
            infer_functions_from_name("office.customerservice.ticket"),
            vec![AgentFunction::CustomerService]
        );
        assert_eq!(
            infer_functions_from_name("office.hr.onboard"),
            vec![AgentFunction::Recruiting]
        );
        assert_eq!(
            infer_functions_from_name("office.operations.deploy"),
            vec![AgentFunction::Operations]
        );
        assert_eq!(
            infer_functions_from_name("office.marketing.campaign"),
            vec![AgentFunction::Marketing]
        );
        assert_eq!(
            infer_functions_from_name("office.admin.user"),
            vec![AgentFunction::Administration]
        );
        // MCP 前缀也识别（mcp.finance.*）。
        assert_eq!(
            infer_functions_from_name("mcp.finance.invoice"),
            vec![AgentFunction::Finance]
        );
        // 无匹配 → 空 vec（通用·所有职能可见）。
        assert!(infer_functions_from_name("generic.tool").is_empty());
    }

    #[test]
    fn c3_skill_to_capability_binds_functions() {
        // C-3：skill_to_capability 的 functions 参数正确绑定到 descriptor。
        let d = skill_to_capability(
            "skill-fin-1",
            "office.finance.reconcile",
            "月末对账技能",
            &["对账".to_string(), "凭证".to_string()],
            &[AgentFunction::Finance],
        );
        assert_eq!(d.functions, vec![AgentFunction::Finance]);
        // Finance 职能可见·CustomerService 不可见。
        assert!(d.visible_to(&AgentFunction::Finance));
        assert!(!d.visible_to(&AgentFunction::CustomerService));
    }

    #[test]
    fn c3_function_scoped_visibility_in_registry() {
        // C-3：注册表按职能过滤——Finance skill 不对 CustomerService 可见。
        let mut r = CapabilityRegistry::new();
        let fin = skill_to_capability(
            "skill-fin",
            "office.finance.ledger",
            "记账技能",
            &["记账".to_string()],
            &[AgentFunction::Finance],
        );
        let cs = skill_to_capability(
            "skill-cs",
            "office.customerservice.reply",
            "客服回复技能",
            &["回复".to_string()],
            &[AgentFunction::CustomerService],
        );
        let general = skill_to_capability(
            "skill-gen",
            "generic.note",
            "通用笔记技能",
            &["笔记".to_string()],
            &[], // 通用
        );
        r.register(fin);
        r.register(cs);
        r.register(general);

        // Finance 职能：见 finance skill + 通用·不见 customer_service skill。
        let fin_caps = r.for_function(&AgentFunction::Finance);
        assert!(fin_caps.iter().any(|c| c.id == "skill-fin"));
        assert!(fin_caps.iter().any(|c| c.id == "skill-gen")); // 通用可见
        assert!(!fin_caps.iter().any(|c| c.id == "skill-cs"));

        // CustomerService 职能：见 customer_service skill + 通用·不见 finance skill。
        let cs_caps = r.for_function(&AgentFunction::CustomerService);
        assert!(cs_caps.iter().any(|c| c.id == "skill-cs"));
        assert!(cs_caps.iter().any(|c| c.id == "skill-gen"));
        assert!(!cs_caps.iter().any(|c| c.id == "skill-fin"));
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

    // ── D-8 search_for_function 职能过滤检索 ──────────────────────────────────

    /// D-8 测试辅助：构造含 Finance/CS/通用 三类能力的注册表。
    fn d8_seed() -> CapabilityRegistry {
        let mut r = CapabilityRegistry::new();
        // Finance 限定：记账
        r.register(
            CapabilityDescriptor::new(
                "office.finance.ledger",
                "记账",
                "记录收支凭证到总账",
                CapabilitySource::Office,
                CapabilityPermission::Operator,
            )
            .with_functions(vec![AgentFunction::Finance])
            .with_keywords(&["记账", "凭证", "ledger"]),
        );
        // CustomerService 限定：工单
        r.register(
            CapabilityDescriptor::new(
                "office.customerservice.ticket",
                "工单",
                "受理客户咨询工单",
                CapabilitySource::Office,
                CapabilityPermission::Operator,
            )
            .with_functions(vec![AgentFunction::CustomerService])
            .with_keywords(&["工单", "客服", "ticket"]),
        );
        // 通用（functions 空）：网页搜索
        r.register(
            CapabilityDescriptor::new(
                "web.search",
                "搜索",
                "搜索网页返回结果",
                CapabilitySource::Builtin,
                CapabilityPermission::Low,
            )
            .with_keywords(&["搜索", "网页", "search"]),
        );
        r
    }

    #[test]
    fn d8_finance_agent_finds_finance_skill_not_cs_skill() {
        let r = d8_seed();
        // Finance agent 搜 "工单" → 不应命中 CustomerService 限定的工单能力。
        let hits = r.search_for_function("工单", &AgentFunction::Finance);
        assert!(
            hits.is_empty(),
            "Finance agent should not see CustomerService ticket skill, got: {:?}",
            hits.iter().map(|c| &c.id).collect::<Vec<_>>()
        );
        // Finance agent 搜 "记账" → 命中自己的记账能力。
        let hits = r.search_for_function("记账", &AgentFunction::Finance);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "office.finance.ledger");
    }

    #[test]
    fn d8_cs_agent_finds_cs_skill_not_finance_skill() {
        let r = d8_seed();
        // CustomerService agent 搜 "记账" → 不应命中 Finance 限定的记账能力。
        let hits = r.search_for_function("记账", &AgentFunction::CustomerService);
        assert!(
            hits.is_empty(),
            "CS agent should not see Finance ledger skill, got: {:?}",
            hits.iter().map(|c| &c.id).collect::<Vec<_>>()
        );
        // CustomerService agent 搜 "工单" → 命中自己的工单能力。
        let hits = r.search_for_function("工单", &AgentFunction::CustomerService);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "office.customerservice.ticket");
    }

    #[test]
    fn d8_general_capability_visible_to_all_functions() {
        let r = d8_seed();
        // 通用能力（functions 空）对所有职能可见——Finance/CS 都能搜到 "搜索"。
        let fin_hits = r.search_for_function("搜索", &AgentFunction::Finance);
        assert_eq!(fin_hits.len(), 1);
        assert_eq!(fin_hits[0].id, "web.search");

        let cs_hits = r.search_for_function("搜索", &AgentFunction::CustomerService);
        assert_eq!(cs_hits.len(), 1);
        assert_eq!(cs_hits[0].id, "web.search");
    }

    #[test]
    fn d8_search_for_function_vs_search_difference() {
        let r = d8_seed();
        // 无职能过滤的 search("工单") → 命中 CS 的工单能力。
        let unfiltered = r.search("工单");
        assert_eq!(unfiltered.len(), 1);
        assert_eq!(unfiltered[0].id, "office.customerservice.ticket");

        // Finance 职能过滤后 → 不命中（被 visible_to 过滤掉）。
        let filtered = r.search_for_function("工单", &AgentFunction::Finance);
        assert!(filtered.is_empty());
    }

    #[test]
    fn d8_skill_to_capability_with_functions_searchable_only_for_matching_function() {
        // D-8 端到端：skill_to_capability 产出带 functions 的 descriptor·
        // search_for_function 按职能过滤——Finance skill 对 CS agent 不可检索。
        let mut r = CapabilityRegistry::new();
        let fin_skill = skill_to_capability(
            "skill-fin-reconcile",
            "office.finance.reconcile",
            "月末对账技能",
            &["对账".to_string(), "月末".to_string()],
            &[AgentFunction::Finance],
        );
        r.register(fin_skill);

        // Finance agent 搜 "对账" → 命中。
        let fin_hits = r.search_for_function("对账", &AgentFunction::Finance);
        assert_eq!(fin_hits.len(), 1);
        assert_eq!(fin_hits[0].id, "skill-fin-reconcile");

        // CS agent 搜 "对账" → 不命中（职能不匹配）。
        let cs_hits = r.search_for_function("对账", &AgentFunction::CustomerService);
        assert!(cs_hits.is_empty());
    }

    // ── D-4 search_with_embedding 向量化检索 ──────────────────────────────────

    use super::SkillVectorSearch;

    /// D-4 测试 mock：返回预设的向量检索结果（模拟 pgvector ANN 返回）。
    struct D4MockVectorSearch {
        results: Vec<(String, f64, String)>,
    }

    #[async_trait::async_trait]
    impl SkillVectorSearch for D4MockVectorSearch {
        async fn search_by_vector(
            &self,
            _query_embedding: &[f32],
            _k: i64,
        ) -> Vec<(String, f64, String)> {
            self.results.clone()
        }
    }

    /// D-4 测试辅助：构造一个最小 SkillEntity 的 entity_json。
    fn d4_skill_json(skill_id: &str, name: &str, description: &str, keywords: &[&str]) -> String {
        use agent_skill::{
            SkillCategory, SkillEntity, SkillEvolution, SkillExtractionMethod, SkillIndex,
            SkillMetadata, SkillMetrics, SkillProvenance, SkillState,
        };
        let now = chrono::Utc::now();
        let skill = SkillEntity {
            skill_id: skill_id.to_string(),
            agent_id: "test-agent".to_string(),
            name: name.to_string(),
            description: description.to_string(),
            version: 1,
            category: SkillCategory::TaskExecution,
            steps: Vec::new(),
            preconditions: Vec::new(),
            postconditions: Vec::new(),
            metrics: SkillMetrics {
                success_rate: 0.9,
                usage_count: 1,
                last_used_at: now,
                avg_execution_time_ms: 10,
                total_executions: 1,
                total_failures: 0,
            },
            provenance: SkillProvenance {
                source_task_ids: vec!["task-test".to_string()],
                extracted_at: now,
                extraction_method: SkillExtractionMethod::Manual,
                parent_skill_id: None,
            },
            evolution: SkillEvolution {
                patch_history: Vec::new(),
                current_version: 1,
                last_evolved_at: now,
                evolution_score: 0.8,
            },
            state: SkillState::Active,
            index: SkillIndex {
                semantic_vector: None,
                trigger_keywords: keywords.iter().map(|s| s.to_string()).collect(),
                scenario_patterns: Vec::new(),
            },
            metadata: SkillMetadata {
                created_at: now,
                updated_at: now,
                created_by: "test".to_string(),
                tags: Vec::new(),
            },
        };
        serde_json::to_string(&skill).unwrap()
    }

    #[tokio::test]
    async fn d4_vector_search_returns_high_score_skill() {
        // 向量检索返回高分类似技能（"ledger 凭证录入"）→ 出现在结果中。
        // 验证：近义查询（query="记账" 但 skill name="office.finance.ledger"）能命中——
        // 这正是子串检索做不到的（"记账" 不是 "office.finance.ledger" 的子串）。
        let mut reg = CapabilityRegistry::new();
        // 注册一个子串可匹配的能力（"记账" 是其 keyword）·验证向量 + 子串合并。
        reg.register(
            CapabilityDescriptor::new(
                "office.finance.bookkeeping",
                "记账",
                "日常记账工具",
                CapabilitySource::Office,
                CapabilityPermission::Operator,
            )
            .with_functions(vec![AgentFunction::Finance])
            .with_keywords(&["记账", "日记账"]),
        );

        let json = d4_skill_json(
            "skill-fin-ledger",
            "office.finance.ledger",
            "ledger 凭证录入",
            &["凭证"],
        );
        let mock = D4MockVectorSearch {
            results: vec![("skill-fin-ledger".to_string(), 0.85, json)],
        };
        let hits = reg
            .search_with_embedding("记账", &[0.1; 384], &mock, &AgentFunction::Finance)
            .await;
        // 向量命中 skill-fin-ledger（"office.finance.ledger" → infer_functions → Finance·Finance agent 可见）
        assert!(
            hits.iter().any(|c| c.id == "skill-fin-ledger"),
            "vector hit skill-fin-ledger should be in results: {:?}",
            hits.iter().map(|c| &c.id).collect::<Vec<_>>()
        );
        // 子串命中 office.finance.bookkeeping（"记账" 是其 keyword·Finance 可见）
        assert!(
            hits.iter().any(|c| c.id == "office.finance.bookkeeping"),
            "substring fallback office.finance.bookkeeping should be merged: {:?}",
            hits.iter().map(|c| &c.id).collect::<Vec<_>>()
        );
        // 向量结果在前
        assert_eq!(hits[0].id, "skill-fin-ledger");
    }

    #[tokio::test]
    async fn d4_threshold_filtering_excludes_low_score() {
        // score <= 0.3 被阈值过滤·不返回。
        let reg = CapabilityRegistry::new();
        let json = d4_skill_json("skill-low", "generic.tool", "低相似度技能", &[]);
        let mock = D4MockVectorSearch {
            results: vec![("skill-low".to_string(), 0.2, json)], // 0.2 < 0.3
        };
        let hits = reg
            .search_with_embedding("anything", &[0.1; 384], &mock, &AgentFunction::General)
            .await;
        assert!(
            hits.is_empty(),
            "score 0.2 should be filtered by threshold 0.3: {:?}",
            hits.iter().map(|c| &c.id).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn d4_threshold_boundary_score_exactly_0_3_excluded() {
        // 边界：score == 0.3 也被过滤（用 > 0.3 严格大于）。
        let reg = CapabilityRegistry::new();
        let json = d4_skill_json("skill-boundary", "generic", "边界分技能", &[]);
        let mock = D4MockVectorSearch {
            results: vec![("skill-boundary".to_string(), 0.3, json)],
        };
        let hits = reg
            .search_with_embedding("q", &[0.1; 384], &mock, &AgentFunction::General)
            .await;
        assert!(
            hits.is_empty(),
            "score == 0.3 should be excluded (strict > 0.3): {:?}",
            hits.iter().map(|c| &c.id).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn d4_function_filtering_excludes_other_function_skills() {
        // Finance skill（name 含 "finance"）不对 CS agent 可见——visible_to 过滤。
        let reg = CapabilityRegistry::new();
        let json = d4_skill_json(
            "skill-fin",
            "office.finance.ledger",
            "记账",
            &["记账"],
        );
        let mock = D4MockVectorSearch {
            results: vec![("skill-fin".to_string(), 0.9, json)],
        };
        let hits = reg
            .search_with_embedding("记账", &[0.1; 384], &mock, &AgentFunction::CustomerService)
            .await;
        assert!(
            hits.is_empty(),
            "Finance skill should not be visible to CS agent: {:?}",
            hits.iter().map(|c| &c.id).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn d4_empty_embedding_falls_back_to_substring() {
        // 空 embedding → 跳过向量检索·纯子串 fallback。
        let mut reg = CapabilityRegistry::new();
        reg.register(
            CapabilityDescriptor::new(
                "web.search",
                "搜索",
                "网页搜索",
                CapabilitySource::Builtin,
                CapabilityPermission::Low,
            )
            .with_keywords(&["搜索"]),
        );
        let mock = D4MockVectorSearch { results: Vec::new() };
        let hits = reg
            .search_with_embedding("搜索", &[], &mock, &AgentFunction::General)
            .await;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "web.search");
    }

    #[tokio::test]
    async fn d4_vector_failure_falls_back_to_substring() {
        // 向量检索返回空（模拟 pg 不可用 / SQL 失败）→ 纯子串 fallback。
        let mut reg = CapabilityRegistry::new();
        reg.register(
            CapabilityDescriptor::new(
                "office.finance.ledger",
                "记账",
                "记录凭证",
                CapabilitySource::Office,
                CapabilityPermission::Operator,
            )
            .with_functions(vec![AgentFunction::Finance])
            .with_keywords(&["记账"]),
        );
        let mock = D4MockVectorSearch { results: Vec::new() };
        let hits = reg
            .search_with_embedding("记账", &[0.1; 384], &mock, &AgentFunction::Finance)
            .await;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "office.finance.ledger");
    }

    #[tokio::test]
    async fn d4_dedup_vector_and_substring_by_id() {
        // 同一 id 同时在向量和子串结果中 → 只出现一次（按 id 去重）。
        let mut reg = CapabilityRegistry::new();
        reg.register(
            CapabilityDescriptor::new(
                "skill-dup",
                "记账",
                "记录凭证",
                CapabilitySource::Skill,
                CapabilityPermission::Operator,
            )
            .with_keywords(&["记账"]),
        );
        let json = d4_skill_json("skill-dup", "记账", "记录凭证", &["记账"]);
        let mock = D4MockVectorSearch {
            results: vec![("skill-dup".to_string(), 0.9, json)],
        };
        let hits = reg
            .search_with_embedding("记账", &[0.1; 384], &mock, &AgentFunction::General)
            .await;
        let count = hits.iter().filter(|c| c.id == "skill-dup").count();
        assert_eq!(count, 1, "dedup should ensure skill-dup appears exactly once");
    }

    #[tokio::test]
    async fn d4_corrupt_entity_json_falls_back_to_skill_id() {
        // entity_json 反序列化失败（脏数据）→ 用 skill_id 兜底构建 descriptor·不崩·返回命中。
        let reg = CapabilityRegistry::new();
        let mock = D4MockVectorSearch {
            results: vec![
                ("skill-corrupt".to_string(), 0.8, "not valid json".to_string()),
            ],
        };
        let hits = reg
            .search_with_embedding("q", &[0.1; 384], &mock, &AgentFunction::General)
            .await;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "skill-corrupt");
        // 兜底 descriptor：name == id == skill_id（无 SkillEntity 可读 name）。
        assert_eq!(hits[0].name, "skill-corrupt");
        assert_eq!(hits[0].source, CapabilitySource::Skill);
    }

    #[tokio::test]
    async fn d4_general_skill_visible_to_all_functions() {
        // 通用 skill（name 不含职能前缀 → infer_functions 返回空 → visible_to 所有职能）。
        let reg = CapabilityRegistry::new();
        let json = d4_skill_json("skill-gen", "generic.note", "通用笔记", &["笔记"]);
        let mock = D4MockVectorSearch {
            results: vec![("skill-gen".to_string(), 0.8, json)],
        };
        // Finance agent 可见
        let fin_hits = reg
            .search_with_embedding("笔记", &[0.1; 384], &mock, &AgentFunction::Finance)
            .await;
        assert!(fin_hits.iter().any(|c| c.id == "skill-gen"));
        // CS agent 也可见
        let cs_hits = reg
            .search_with_embedding("笔记", &[0.1; 384], &mock, &AgentFunction::CustomerService)
            .await;
        assert!(cs_hits.iter().any(|c| c.id == "skill-gen"));
    }

    #[tokio::test]
    async fn d4_multiple_vector_hits_preserve_pg_order() {
        // 多条向量命中 → 按 pg 返回顺序（score 降序·由 SQL ORDER BY 保证）保留。
        let reg = CapabilityRegistry::new();
        let json1 = d4_skill_json("skill-a", "generic.a", "能力 A", &[]);
        let json2 = d4_skill_json("skill-b", "generic.b", "能力 B", &[]);
        let mock = D4MockVectorSearch {
            results: vec![
                ("skill-a".to_string(), 0.9, json1),
                ("skill-b".to_string(), 0.7, json2),
            ],
        };
        let hits = reg
            .search_with_embedding("q", &[0.1; 384], &mock, &AgentFunction::General)
            .await;
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].id, "skill-a"); // score 0.9 在前
        assert_eq!(hits[1].id, "skill-b"); // score 0.7 在后
    }
}
