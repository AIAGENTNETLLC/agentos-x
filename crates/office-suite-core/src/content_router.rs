//! 内容自动各归各位路由层（A-19·版型核心·跨切）。
//!
//! 办公套件区别于"一堆独立库"的一等能力（审计结论）：agent / 系统产出一份内容
//! （文档 / 票据 / 合同 / 发票 / 邮件 / 任务 / 代码…）后，**无需调用方手动选库**——
//! 由本路由层
//!
//! 1. **识别类型**（[`classify`]）：显式标注 > 结构特征 > MIME / 扩展名 > 未知兜底；
//! 2. **决定去向**（[`ContentRoute`]）：文档→office-docs·发票→office-fapiao/ledger·
//!    合同→office-ledger·票据→office-ledger·任务→Forge·代码→Forgejo·邮件→MAIL…；
//! 3. **分发入库**（[`ContentRouter::dispatch`]）：把内容交给注册在对应去向上的
//!    [`ContentSink`]，由各 office crate（或其适配器）真正落到自己的库。
//!
//! # 解耦设计（为何 sink 用 trait）
//! office-suite-core 是各 office-* crate 的**依赖底座**（依赖方向：crate → core），core
//! 不能反向 import 具体 store（会成环 + 把 PG/各域类型拖进 core）。因此本层只定义
//! **分类逻辑 + 去向枚举 + [`ContentSink`] 接口**；各 crate 在自己侧实现 sink 适配器
//! （把 [`ClassifiedContent`] 翻成自己的 `NewDocument` / `IssueIntent` / `NewContract`…
//! 并落库），在应用启动时把 sink 注册进 [`ContentRouter`]。core 只负责"识别 + 找对
//! 收口 + 转交 + 未知兜底"，不碰各域业务表。
//!
//! # agent 自知
//! [`register_content_router_capabilities`] 把"产出会自动归位"这一能力注册进
//! [`OfficeCapabilityRegistry`]，让 agent 规划时知道：我产出内容会被自动识别并入对应库，
//! 不需要我自己挑库。

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::capability::{
    OfficeCapability, OfficeCapabilityCategory, OfficeCapabilityError, OfficeCapabilityRegistry,
};

// ── 内容类型 ─────────────────────────────────────────────────────────────────

/// 被路由的内容类型（识别目标）。
///
/// 稳定 snake_case 名见 [`ContentKind::as_str`]（写审计 / 显式标注 hint 用·改名断链）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    /// 普通文档 / 知识库条目（markdown / 富文本 / wiki 页）。
    Document,
    /// 发票（增值税发票·开 / 收）。
    Fapiao,
    /// 合同（采购 / 销售 / 框架协议）。
    Contract,
    /// 票据 / 单据（报销凭证 / 收据 / 扫描档案·非发票类财务凭证）。
    Receipt,
    /// 邮件（往来邮件·投递 / 归档）。
    Email,
    /// 任务（待办 / 工单 / 协作任务）。
    Task,
    /// 代码（源码 / 补丁 / diff）。
    Code,
    /// 未能识别（兜底·进未归类暂存区·等人工 / 后续重判）。
    Unknown,
}

impl ContentKind {
    /// 稳定 snake_case 名（审计 / 显式 hint 解析用）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Fapiao => "fapiao",
            Self::Contract => "contract",
            Self::Receipt => "receipt",
            Self::Email => "email",
            Self::Task => "task",
            Self::Code => "code",
            Self::Unknown => "unknown",
        }
    }

    /// 从显式标注字符串解析类型（大小写不敏感·容错常见同义词）。
    /// 解析不出返回 `None`（交回上层继续走结构 / MIME 推断）。
    pub fn parse_hint(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "document" | "doc" | "wiki" | "knowledge" | "文档" => Some(Self::Document),
            "fapiao" | "invoice" | "发票" => Some(Self::Fapiao),
            "contract" | "agreement" | "合同" => Some(Self::Contract),
            "receipt" | "bill" | "ticket" | "票据" | "单据" => Some(Self::Receipt),
            "email" | "mail" | "邮件" => Some(Self::Email),
            "task" | "todo" | "issue" | "任务" => Some(Self::Task),
            "code" | "source" | "patch" | "diff" | "代码" => Some(Self::Code),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

// ── 去向 ─────────────────────────────────────────────────────────────────────

/// 内容去向（路由目标库 / 系统）。一个去向对应一个 [`ContentSink`] 注册槽。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentRoute {
    /// office-docs（文档知识库）。
    OfficeDocs,
    /// office-fapiao（发票开 / 收）。
    OfficeFapiao,
    /// office-ledger（合同 / 票据记账库）。
    OfficeLedger,
    /// MAIL（自有邮件产品线）。
    Mail,
    /// Forge（任务 / 工单协作系统）。
    Forge,
    /// Forgejo（代码库）。
    Forgejo,
    /// 未归类暂存区（兜底·Unknown 内容落此等重判 / 人工分拣）。
    Unsorted,
}

impl ContentRoute {
    /// 稳定 snake_case 名（审计 / 注册 key 用）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OfficeDocs => "office_docs",
            Self::OfficeFapiao => "office_fapiao",
            Self::OfficeLedger => "office_ledger",
            Self::Mail => "mail",
            Self::Forge => "forge",
            Self::Forgejo => "forgejo",
            Self::Unsorted => "unsorted",
        }
    }
}

/// 内容类型 → 去向的规范映射（识别后据此找收口）。
///
/// 这是"各归各位"的核心查找表：发票走 office-fapiao·合同 / 票据走 office-ledger·
/// 文档走 office-docs·邮件走 MAIL·任务走 Forge·代码走 Forgejo·未知落暂存区。
pub fn route_for(kind: ContentKind) -> ContentRoute {
    match kind {
        ContentKind::Document => ContentRoute::OfficeDocs,
        ContentKind::Fapiao => ContentRoute::OfficeFapiao,
        ContentKind::Contract => ContentRoute::OfficeLedger,
        ContentKind::Receipt => ContentRoute::OfficeLedger,
        ContentKind::Email => ContentRoute::Mail,
        ContentKind::Task => ContentRoute::Forge,
        ContentKind::Code => ContentRoute::Forgejo,
        ContentKind::Unknown => ContentRoute::Unsorted,
    }
}

// ── 分类输入 + 结果 ──────────────────────────────────────────────────────────

/// 待识别内容（分类输入·调用方产出内容时填）。
///
/// 字段都是可选信号·识别按优先级择最强者用（见 [`classify`]）：
/// 显式 `hint` > 结构特征 `structured` > `mime` / `filename` 扩展名 > 未知兜底。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClassifyInput {
    /// 显式类型标注（调用方明确知道类型时直接给·最高优先级）。
    pub hint: Option<String>,
    /// MIME 类型（如 `application/pdf`·`text/markdown`·`message/rfc822`）。
    pub mime: Option<String>,
    /// 文件名（用扩展名兜底推断·如 `合同.pdf`·`readme.md`·`patch.diff`）。
    pub filename: Option<String>,
    /// 结构化标记字段（产出对象已带结构语义时给·如 `{"invoice_no": "..."}` 表发票）。
    /// 这是介于显式 hint 与 MIME 之间的强信号：对象自己的字段暴露了它是什么。
    pub structured: Option<serde_json::Value>,
    /// 内容主体（落库用·分类本身一般不读·留给 sink）。
    pub body: Option<serde_json::Value>,
}

impl ClassifyInput {
    /// 仅给显式标注的最小输入（常用）。
    pub fn with_hint(hint: impl Into<String>) -> Self {
        Self {
            hint: Some(hint.into()),
            ..Default::default()
        }
    }
}

/// 识别结果：类型 + 去向 + 识别依据（审计可解释）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classification {
    /// 识别出的内容类型。
    pub kind: ContentKind,
    /// 据类型推导的去向。
    pub route: ContentRoute,
    /// 识别依据（哪条信号命中·审计 / 调试用）。
    pub basis: ClassifyBasis,
}

/// 识别依据（命中的信号源·按优先级）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassifyBasis {
    /// 命中显式标注 hint。
    ExplicitHint,
    /// 命中结构化字段特征。
    Structured,
    /// 命中 MIME 类型。
    Mime,
    /// 命中文件名扩展名。
    Extension,
    /// 无信号命中·走未知兜底。
    Fallback,
}

/// 识别 + 携带原始输入的已分类内容（交给 sink 落库）。
#[derive(Debug, Clone)]
pub struct ClassifiedContent {
    /// 识别结果。
    pub classification: Classification,
    /// 原始输入（sink 据此翻成自己的入库结构）。
    pub input: ClassifyInput,
}

// ── 识别逻辑 ─────────────────────────────────────────────────────────────────

/// 识别内容类型，并据类型给出去向 + 识别依据。
///
/// 优先级（强信号优先·先到先得）：
/// 1. 显式 `hint`（[`ContentKind::parse_hint`] 能解析）；
/// 2. 结构化字段特征（对象自带的判别字段）；
/// 3. MIME 类型；
/// 4. 文件名扩展名；
/// 5. 全不命中 → [`ContentKind::Unknown`]（落暂存区·兜底不丢内容）。
pub fn classify(input: &ClassifyInput) -> Classification {
    // 1. 显式标注最高优先。
    if let Some(h) = &input.hint {
        if let Some(kind) = ContentKind::parse_hint(h) {
            return Classification {
                kind,
                route: route_for(kind),
                basis: ClassifyBasis::ExplicitHint,
            };
        }
    }

    // 2. 结构化字段特征（对象自己暴露了它是什么）。
    if let Some(v) = &input.structured {
        if let Some(kind) = classify_structured(v) {
            return Classification {
                kind,
                route: route_for(kind),
                basis: ClassifyBasis::Structured,
            };
        }
    }

    // 3. MIME。
    if let Some(m) = &input.mime {
        if let Some(kind) = classify_mime(m) {
            return Classification {
                kind,
                route: route_for(kind),
                basis: ClassifyBasis::Mime,
            };
        }
    }

    // 4. 文件名扩展名。
    if let Some(f) = &input.filename {
        if let Some(kind) = classify_extension(f) {
            return Classification {
                kind,
                route: route_for(kind),
                basis: ClassifyBasis::Extension,
            };
        }
    }

    // 5. 兜底：未知·落暂存区·不丢。
    Classification {
        kind: ContentKind::Unknown,
        route: route_for(ContentKind::Unknown),
        basis: ClassifyBasis::Fallback,
    }
}

/// 结构化字段特征识别：看对象里有没有判别性 key。
fn classify_structured(v: &serde_json::Value) -> Option<ContentKind> {
    let obj = v.as_object()?;
    let has = |k: &str| obj.contains_key(k);
    // 显式 content_kind 字段（产出方在对象内自报）。
    if let Some(k) = obj.get("content_kind").and_then(|x| x.as_str()) {
        if let Some(kind) = ContentKind::parse_hint(k) {
            return Some(kind);
        }
    }
    // 发票：有发票号 / 税额这类专属字段。
    if has("invoice_no") || has("fapiao_code") || has("tax_amount") || has("发票号码") {
        return Some(ContentKind::Fapiao);
    }
    // 合同：合同编号 / 甲乙方 / 合同方向。
    if has("contract_no") || has("party_a") || has("party_b") || has("合同编号") {
        return Some(ContentKind::Contract);
    }
    // 票据 / 单据：报销 / 收据类凭证字段。
    if has("receipt_no") || has("expense_id") || has("reimbursement") || has("票据号") {
        return Some(ContentKind::Receipt);
    }
    // 邮件：rfc822 头部字段。
    if (has("to") && has("subject")) || has("rfc822") || has("message_id") {
        return Some(ContentKind::Email);
    }
    // 任务：标题 + 状态 + 指派这类工单字段。
    if has("task_id") || (has("title") && has("assignee")) || has("workitem") {
        return Some(ContentKind::Task);
    }
    // 代码：diff / patch / 仓库字段。
    if has("diff") || has("patch") || has("repo") || has("commit") {
        return Some(ContentKind::Code);
    }
    // 文档：标题 + 正文 / markdown 字段。
    if has("markdown") || (has("title") && has("body")) || has("doc_type") {
        return Some(ContentKind::Document);
    }
    None
}

/// MIME 类型识别。
fn classify_mime(mime: &str) -> Option<ContentKind> {
    let m = mime.trim().to_ascii_lowercase();
    // 取主类型（去掉 ;charset=… 参数）。
    let m = m.split(';').next().unwrap_or(&m).trim();
    match m {
        "message/rfc822" => Some(ContentKind::Email),
        "text/markdown" | "text/html" | "application/vnd.oasis.opendocument.text" => {
            Some(ContentKind::Document)
        }
        "text/x-diff" | "text/x-patch" | "application/x-patch" => Some(ContentKind::Code),
        // PDF 太泛（发票 / 合同 / 票据都可能），不在 MIME 层武断归类·留给结构 / 扩展名 / hint。
        _ => {
            if m.starts_with("text/x-") && (m.contains("rust") || m.contains("python")) {
                Some(ContentKind::Code)
            } else {
                None
            }
        }
    }
}

/// 文件名扩展名识别（最弱信号·兜底前最后一档）。
fn classify_extension(filename: &str) -> Option<ContentKind> {
    let lower = filename.trim().to_ascii_lowercase();
    let ext = lower.rsplit('.').next()?;
    if ext == lower {
        // 没有点 → 无扩展名。
        return None;
    }
    match ext {
        "md" | "markdown" | "rst" | "txt" | "doc" | "docx" | "odt" => Some(ContentKind::Document),
        "eml" | "msg" => Some(ContentKind::Email),
        "diff" | "patch" | "rs" | "py" | "ts" | "js" | "go" | "java" | "c" | "cpp" => {
            Some(ContentKind::Code)
        }
        // pdf / xlsx 等过泛不据扩展名武断归类。
        _ => None,
    }
}

// ── 收口接口（各 crate 实现） ─────────────────────────────────────────────────

/// 一条内容被收下后的回执（落库结果·审计用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IngestReceipt {
    /// 实际落到的去向。
    pub route: ContentRoute,
    /// 落库后业务系统给的稳定 id（如文档 id / 发票 id / 任务 id）。
    pub stored_id: String,
    /// 收口侧的人类可读说明（中文·可空）。
    pub note: Option<String>,
}

/// 内容收口接口：一个去向上的库由它的 [`ContentSink`] 实现真正落库。
///
/// 各 office-* crate（或薄适配器）实现本 trait，把 [`ClassifiedContent`] 翻成自己的
/// 入库结构（`NewDocument` / `IssueIntent` / `NewContract`…）并落到自己的 PG 库 / 外部系统，
/// 然后注册进 [`ContentRouter`]。core 不感知具体落库细节。
#[async_trait]
pub trait ContentSink: Send + Sync {
    /// 本 sink 负责的去向。
    fn route(&self) -> ContentRoute;

    /// 收下并落库一条已分类内容，返回回执。
    async fn ingest(&self, content: &ClassifiedContent) -> Result<IngestReceipt, ContentRouteError>;
}

// ── 错误 ─────────────────────────────────────────────────────────────────────

/// 路由 / 分发错误。
#[derive(Debug, Error)]
pub enum ContentRouteError {
    /// 识别出的去向没有注册任何 sink（库未接线）。
    #[error("no sink registered for route: {0}")]
    NoSinkForRoute(&'static str),
    /// 该去向已注册过 sink（重复注册）。
    #[error("sink already registered for route: {0}")]
    DuplicateSink(&'static str),
    /// sink 落库失败（带收口侧原因）。
    #[error("sink ingest failed for route {route}: {reason}")]
    IngestFailed {
        route: &'static str,
        reason: String,
    },
}

// ── 路由器 ───────────────────────────────────────────────────────────────────

/// 内容路由器：持有各去向的 sink，识别 + 转交一条内容到对应库。
///
/// 用法：应用启动时为各 office-* crate 注册 sink（[`register_sink`](Self::register_sink)），
/// 然后任何产出内容只管丢给 [`dispatch`](Self::dispatch)，由路由器识别 + 找收口 + 落库。
#[derive(Default)]
pub struct ContentRouter {
    sinks: BTreeMap<ContentRoute, Box<dyn ContentSink>>,
}

impl ContentRouter {
    /// 新建空路由器（未注册任何 sink）。
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册一个去向的 sink（同一去向只能注册一次）。
    pub fn register_sink(&mut self, sink: Box<dyn ContentSink>) -> Result<(), ContentRouteError> {
        let route = sink.route();
        if self.sinks.contains_key(&route) {
            return Err(ContentRouteError::DuplicateSink(route.as_str()));
        }
        self.sinks.insert(route, sink);
        Ok(())
    }

    /// 是否已为某去向注册 sink。
    pub fn has_sink(&self, route: ContentRoute) -> bool {
        self.sinks.contains_key(&route)
    }

    /// 已注册 sink 数量。
    pub fn sink_count(&self) -> usize {
        self.sinks.len()
    }

    /// 只识别 + 给去向，不落库（dry-run / 预览用）。
    pub fn route(&self, input: &ClassifyInput) -> Classification {
        classify(input)
    }

    /// 识别 + 分发：识别类型 → 找对应去向 sink → 落库 → 回执。
    ///
    /// 未知类型走兜底去向（[`ContentRoute::Unsorted`]）：若注册了暂存 sink 则落暂存区，
    /// 否则返 [`ContentRouteError::NoSinkForRoute`]（明确告知"未归类库未接线"·不静默吞内容）。
    pub async fn dispatch(
        &self,
        input: ClassifyInput,
    ) -> Result<IngestReceipt, ContentRouteError> {
        let classification = classify(&input);
        let route = classification.route;
        let sink = self
            .sinks
            .get(&route)
            .ok_or(ContentRouteError::NoSinkForRoute(route.as_str()))?;
        let content = ClassifiedContent {
            classification,
            input,
        };
        sink.ingest(&content).await
    }
}

impl std::fmt::Debug for ContentRouter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContentRouter")
            .field(
                "routes",
                &self.sinks.keys().map(|r| r.as_str()).collect::<Vec<_>>(),
            )
            .finish()
    }
}

// ── capability 注册（agent 自知"产出自动归位"） ───────────────────────────────

/// 内容路由能力 id。
pub mod capability_ids {
    /// 内容自动归位：产出一份内容会被自动识别类型并入对应库。
    pub const AUTO_FILE: &str = "office.content.auto_file";
    /// 内容类型识别（只识别不落库·预览去向）。
    pub const CLASSIFY: &str = "office.content.classify";
}

/// 把内容路由能力注册进办公能力目录·让 agent 规划时自知：
/// 我产出的内容（文档 / 票据 / 合同 / 发票 / 邮件 / 任务 / 代码）会被自动识别并入对应库，
/// 不需要我自己挑库。
pub fn register_content_router_capabilities(
    registry: &mut OfficeCapabilityRegistry,
) -> Result<(), OfficeCapabilityError> {
    // 内容路由跨所有业务域·归类到 Docs 类别下作为载体（无专属 Router 类别·避免膨胀枚举）。
    let cat = OfficeCapabilityCategory::Docs;
    registry.register(OfficeCapability::new(
        capability_ids::AUTO_FILE,
        cat,
        "内容自动归位：产出文档 / 票据 / 合同 / 发票 / 邮件 / 任务 / 代码后自动识别类型并入对应库，无需手动选库",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::CLASSIFY,
        cat,
        "内容类型识别：只识别一份内容的类型与应去向（不落库·预览 / 校验用）",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── 类型识别 ──────────────────────────────────────────────────────────

    #[test]
    fn explicit_hint_wins_over_everything() {
        // hint=合同·但 MIME 说 markdown·结构像发票 → 仍按 hint 走合同。
        let input = ClassifyInput {
            hint: Some("合同".into()),
            mime: Some("text/markdown".into()),
            structured: Some(serde_json::json!({"invoice_no": "X"})),
            filename: Some("a.md".into()),
            body: None,
        };
        let c = classify(&input);
        assert_eq!(c.kind, ContentKind::Contract);
        assert_eq!(c.route, ContentRoute::OfficeLedger);
        assert_eq!(c.basis, ClassifyBasis::ExplicitHint);
    }

    #[test]
    fn structured_fields_detect_fapiao_and_contract() {
        let fapiao = classify(&ClassifyInput {
            structured: Some(serde_json::json!({"invoice_no": "1234", "tax_amount": 13})),
            ..Default::default()
        });
        assert_eq!(fapiao.kind, ContentKind::Fapiao);
        assert_eq!(fapiao.route, ContentRoute::OfficeFapiao);
        assert_eq!(fapiao.basis, ClassifyBasis::Structured);

        let contract = classify(&ClassifyInput {
            structured: Some(serde_json::json!({"contract_no": "HT-1", "party_a": "甲"})),
            ..Default::default()
        });
        assert_eq!(contract.kind, ContentKind::Contract);
        assert_eq!(contract.route, ContentRoute::OfficeLedger);
    }

    #[test]
    fn structured_content_kind_field_is_honored() {
        let c = classify(&ClassifyInput {
            structured: Some(serde_json::json!({"content_kind": "task", "title": "x"})),
            ..Default::default()
        });
        assert_eq!(c.kind, ContentKind::Task);
        assert_eq!(c.route, ContentRoute::Forge);
    }

    #[test]
    fn mime_detects_email_document_code() {
        assert_eq!(
            classify(&ClassifyInput {
                mime: Some("message/rfc822".into()),
                ..Default::default()
            })
            .kind,
            ContentKind::Email
        );
        assert_eq!(
            classify(&ClassifyInput {
                mime: Some("text/markdown; charset=utf-8".into()),
                ..Default::default()
            })
            .kind,
            ContentKind::Document
        );
        assert_eq!(
            classify(&ClassifyInput {
                mime: Some("text/x-patch".into()),
                ..Default::default()
            })
            .kind,
            ContentKind::Code
        );
    }

    #[test]
    fn extension_is_weakest_signal() {
        let c = classify(&ClassifyInput {
            filename: Some("notes.md".into()),
            ..Default::default()
        });
        assert_eq!(c.kind, ContentKind::Document);
        assert_eq!(c.basis, ClassifyBasis::Extension);

        let code = classify(&ClassifyInput {
            filename: Some("fix.diff".into()),
            ..Default::default()
        });
        assert_eq!(code.kind, ContentKind::Code);
    }

    #[test]
    fn pdf_is_not_classified_by_mime_or_extension_alone() {
        // PDF 太泛·无其它信号 → 落未知兜底（不武断归类）。
        let c = classify(&ClassifyInput {
            mime: Some("application/pdf".into()),
            filename: Some("scan.pdf".into()),
            ..Default::default()
        });
        assert_eq!(c.kind, ContentKind::Unknown);
        assert_eq!(c.route, ContentRoute::Unsorted);
        assert_eq!(c.basis, ClassifyBasis::Fallback);
    }

    #[test]
    fn unknown_falls_back_to_unsorted_not_lost() {
        let c = classify(&ClassifyInput::default());
        assert_eq!(c.kind, ContentKind::Unknown);
        assert_eq!(c.route, ContentRoute::Unsorted);
        assert_eq!(c.basis, ClassifyBasis::Fallback);
    }

    #[test]
    fn unparseable_hint_falls_through_to_structured() {
        // hint 解析不出 → 继续走结构特征。
        let c = classify(&ClassifyInput {
            hint: Some("乱写的类型".into()),
            structured: Some(serde_json::json!({"diff": "..."})),
            ..Default::default()
        });
        assert_eq!(c.kind, ContentKind::Code);
        assert_eq!(c.route, ContentRoute::Forgejo);
        assert_eq!(c.basis, ClassifyBasis::Structured);
    }

    #[test]
    fn route_for_maps_every_kind() {
        assert_eq!(route_for(ContentKind::Document), ContentRoute::OfficeDocs);
        assert_eq!(route_for(ContentKind::Fapiao), ContentRoute::OfficeFapiao);
        assert_eq!(route_for(ContentKind::Contract), ContentRoute::OfficeLedger);
        assert_eq!(route_for(ContentKind::Receipt), ContentRoute::OfficeLedger);
        assert_eq!(route_for(ContentKind::Email), ContentRoute::Mail);
        assert_eq!(route_for(ContentKind::Task), ContentRoute::Forge);
        assert_eq!(route_for(ContentKind::Code), ContentRoute::Forgejo);
        assert_eq!(route_for(ContentKind::Unknown), ContentRoute::Unsorted);
    }

    // ── 路由分发 ──────────────────────────────────────────────────────────

    /// 测试用桩 sink：记录收到的内容·回固定回执。
    struct StubSink {
        route: ContentRoute,
    }

    #[async_trait]
    impl ContentSink for StubSink {
        fn route(&self) -> ContentRoute {
            self.route
        }
        async fn ingest(
            &self,
            content: &ClassifiedContent,
        ) -> Result<IngestReceipt, ContentRouteError> {
            Ok(IngestReceipt {
                route: self.route,
                stored_id: format!("stub-{}", content.classification.kind.as_str()),
                note: Some("桩 sink 落库".into()),
            })
        }
    }

    #[tokio::test]
    async fn dispatch_routes_to_registered_sink() {
        let mut router = ContentRouter::new();
        router
            .register_sink(Box::new(StubSink {
                route: ContentRoute::OfficeFapiao,
            }))
            .unwrap();
        assert!(router.has_sink(ContentRoute::OfficeFapiao));

        let receipt = router
            .dispatch(ClassifyInput {
                structured: Some(serde_json::json!({"invoice_no": "INV-1"})),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(receipt.route, ContentRoute::OfficeFapiao);
        assert_eq!(receipt.stored_id, "stub-fapiao");
    }

    #[tokio::test]
    async fn dispatch_missing_sink_errors_clearly_not_silent() {
        let router = ContentRouter::new();
        // 无任何 sink·发票内容找不到收口 → 明确报错（不静默吞）。
        let err = router
            .dispatch(ClassifyInput::with_hint("发票"))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            ContentRouteError::NoSinkForRoute("office_fapiao")
        ));
    }

    #[tokio::test]
    async fn unknown_content_dispatches_to_unsorted_sink() {
        let mut router = ContentRouter::new();
        router
            .register_sink(Box::new(StubSink {
                route: ContentRoute::Unsorted,
            }))
            .unwrap();
        // 无信号 → Unknown → 落暂存 sink·不丢。
        let receipt = router.dispatch(ClassifyInput::default()).await.unwrap();
        assert_eq!(receipt.route, ContentRoute::Unsorted);
        assert_eq!(receipt.stored_id, "stub-unknown");
    }

    #[test]
    fn register_duplicate_sink_rejected() {
        let mut router = ContentRouter::new();
        router
            .register_sink(Box::new(StubSink {
                route: ContentRoute::OfficeDocs,
            }))
            .unwrap();
        let err = router
            .register_sink(Box::new(StubSink {
                route: ContentRoute::OfficeDocs,
            }))
            .unwrap_err();
        assert!(matches!(err, ContentRouteError::DuplicateSink("office_docs")));
        assert_eq!(router.sink_count(), 1);
    }

    #[test]
    fn capability_registration_makes_agent_self_aware() {
        let mut reg = OfficeCapabilityRegistry::new();
        register_content_router_capabilities(&mut reg).unwrap();
        assert!(reg.get(capability_ids::AUTO_FILE).is_some());
        assert!(reg.get(capability_ids::CLASSIFY).is_some());
    }
}
