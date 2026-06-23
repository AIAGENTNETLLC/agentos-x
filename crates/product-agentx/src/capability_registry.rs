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

use crate::agent_function::AgentFunction;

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
}
