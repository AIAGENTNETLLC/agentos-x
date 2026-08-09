//! Scene graph v0 — pure apply/validate (no I/O).

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const GRAPH_SCHEMA: &str = "agentos.live_view.graph.v0";
pub const PATCH_SCHEMA: &str = "agentos.live_view.patch.v0";
pub const MAX_MARKDOWN_LEN: usize = 256 * 1024;
pub const MAX_DOCUMENT_LEN: usize = 2 * 1024 * 1024;
pub const MAX_TABLE_ROWS: usize = 500;
pub const MAX_TABLE_COLS: usize = 64;

/// Full primary node set (FULL delivery). Unknown wire types degrade (allowed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeType {
    Region,
    Markdown,
    Table,
    Text,
    Empty,
    Document,
    Image,
    Video,
    Progress,
    Diff,
    AskBar,
}

impl NodeType {
    pub fn as_str(&self) -> &'static str {
        match self {
            NodeType::Region => "region",
            NodeType::Markdown => "markdown",
            NodeType::Table => "table",
            NodeType::Text => "text",
            NodeType::Empty => "empty",
            NodeType::Document => "document",
            NodeType::Image => "image",
            NodeType::Video => "video",
            NodeType::Progress => "progress",
            NodeType::Diff => "diff",
            NodeType::AskBar => "ask_bar",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "region" => Some(NodeType::Region),
            "markdown" => Some(NodeType::Markdown),
            "table" => Some(NodeType::Table),
            "text" => Some(NodeType::Text),
            "empty" => Some(NodeType::Empty),
            "document" => Some(NodeType::Document),
            "image" => Some(NodeType::Image),
            "video" => Some(NodeType::Video),
            "progress" => Some(NodeType::Progress),
            "diff" => Some(NodeType::Diff),
            "ask_bar" => Some(NodeType::AskBar),
            _ => None,
        }
    }

    pub fn all_primary() -> &'static [NodeType] {
        &[
            NodeType::Region,
            NodeType::Markdown,
            NodeType::Table,
            NodeType::Text,
            NodeType::Empty,
            NodeType::Document,
            NodeType::Image,
            NodeType::Video,
            NodeType::Progress,
            NodeType::Diff,
            NodeType::AskBar,
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    #[serde(rename = "type")]
    pub node_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub props: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SceneGraph {
    pub schema: String,
    pub scene_id: String,
    pub rev: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default = "default_layout")]
    pub layout: String,
    pub root: Node,
}

fn default_layout() -> String {
    "single".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchOp {
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<Node>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    #[error("invalid graph: {0}")]
    InvalidGraph(String),
    #[error("rev conflict: base_rev={base} current={current}")]
    RevConflict { base: u64, current: u64 },
    #[error("node not found: {0}")]
    NodeNotFound(String),
    #[error("unknown op: {0}")]
    UnknownOp(String),
    #[error("patch missing field: {0}")]
    MissingField(String),
}

pub fn empty_idle_graph(scene_id: &str) -> SceneGraph {
    SceneGraph {
        schema: GRAPH_SCHEMA.into(),
        scene_id: scene_id.into(),
        rev: 1,
        title: "Live View".into(),
        task_id: None,
        layout: "single".into(),
        root: Node {
            id: "root".into(),
            node_type: "region".into(),
            slot: Some("main".into()),
            props: None,
            children: vec![Node {
                id: "idle".into(),
                node_type: "empty".into(),
                slot: None,
                props: Some(serde_json::json!({
                    "content": "AgentOS Live View — waiting for agent scene"
                })),
                children: vec![],
            }],
        },
    }
}

pub fn validate_graph(g: &SceneGraph) -> Result<(), ApplyError> {
    if g.schema != GRAPH_SCHEMA {
        return Err(ApplyError::InvalidGraph(format!(
            "schema must be {GRAPH_SCHEMA}"
        )));
    }
    if g.scene_id.trim().is_empty() {
        return Err(ApplyError::InvalidGraph("scene_id empty".into()));
    }
    if g.rev == 0 {
        return Err(ApplyError::InvalidGraph("rev must be >= 1".into()));
    }
    validate_node(&g.root, true)
}

fn prop_str<'a>(n: &'a Node, key: &str) -> Option<&'a str> {
    n.props
        .as_ref()
        .and_then(|p| p.get(key))
        .and_then(|c| c.as_str())
}

fn validate_node(n: &Node, is_root: bool) -> Result<(), ApplyError> {
    if n.id.trim().is_empty() {
        return Err(ApplyError::InvalidGraph("node id empty".into()));
    }
    // Unknown wire types: degrade (allow) so older/newer peers don't crash.
    let Some(ty) = NodeType::parse(&n.node_type) else {
        for c in &n.children {
            validate_node(c, false)?;
        }
        return Ok(());
    };
    if is_root && ty != NodeType::Region {
        return Err(ApplyError::InvalidGraph(
            "root must be type=region".into(),
        ));
    }
    match ty {
        NodeType::Region => {
            for c in &n.children {
                validate_node(c, false)?;
            }
        }
        NodeType::Markdown | NodeType::Text => {
            let content = prop_str(n, "content").unwrap_or("");
            if content.len() > MAX_MARKDOWN_LEN {
                return Err(ApplyError::InvalidGraph(format!(
                    "content too long: {} > {MAX_MARKDOWN_LEN}",
                    content.len()
                )));
            }
            if !n.children.is_empty() {
                return Err(ApplyError::InvalidGraph(
                    "leaf nodes cannot have children".into(),
                ));
            }
        }
        NodeType::Document => {
            let content = prop_str(n, "content").unwrap_or("");
            let path = prop_str(n, "path").unwrap_or("");
            if content.is_empty() && path.is_empty() {
                return Err(ApplyError::InvalidGraph(
                    "document requires content or path".into(),
                ));
            }
            if content.len() > MAX_DOCUMENT_LEN {
                return Err(ApplyError::InvalidGraph(format!(
                    "document content too long: {} > {MAX_DOCUMENT_LEN}",
                    content.len()
                )));
            }
            if !n.children.is_empty() {
                return Err(ApplyError::InvalidGraph(
                    "document cannot have children".into(),
                ));
            }
        }
        NodeType::Image | NodeType::Video => {
            let path = prop_str(n, "path").or_else(|| prop_str(n, "uri")).unwrap_or("");
            let data = prop_str(n, "data").unwrap_or("");
            if path.is_empty() && data.is_empty() {
                return Err(ApplyError::InvalidGraph(format!(
                    "{} requires path, uri, or data",
                    ty.as_str()
                )));
            }
            if !n.children.is_empty() {
                return Err(ApplyError::InvalidGraph(format!(
                    "{} cannot have children",
                    ty.as_str()
                )));
            }
        }
        NodeType::Progress => {
            if let Some(v) = n
                .props
                .as_ref()
                .and_then(|p| p.get("value"))
                .and_then(|x| x.as_f64())
            {
                if !(0.0..=100.0).contains(&v) {
                    return Err(ApplyError::InvalidGraph(
                        "progress.value must be 0..=100".into(),
                    ));
                }
            }
            if !n.children.is_empty() {
                return Err(ApplyError::InvalidGraph(
                    "progress cannot have children".into(),
                ));
            }
        }
        NodeType::Diff => {
            // left/right content optional but size-capped when present
            for key in ["left", "right", "content"] {
                let s = prop_str(n, key).unwrap_or("");
                if s.len() > MAX_MARKDOWN_LEN {
                    return Err(ApplyError::InvalidGraph(format!(
                        "diff.{key} too long"
                    )));
                }
            }
            if !n.children.is_empty() {
                return Err(ApplyError::InvalidGraph(
                    "diff cannot have children".into(),
                ));
            }
        }
        NodeType::AskBar => {
            let _ = prop_str(n, "prompt").or_else(|| prop_str(n, "content"));
            if !n.children.is_empty() {
                return Err(ApplyError::InvalidGraph(
                    "ask_bar cannot have children".into(),
                ));
            }
        }
        NodeType::Table => {
            let props = n.props.as_ref().ok_or_else(|| {
                ApplyError::InvalidGraph("table requires props".into())
            })?;
            let cols = props
                .get("columns")
                .and_then(|c| c.as_array())
                .ok_or_else(|| ApplyError::InvalidGraph("table.columns required".into()))?;
            if cols.is_empty() || cols.len() > MAX_TABLE_COLS {
                return Err(ApplyError::InvalidGraph(format!(
                    "table.columns length invalid: {}",
                    cols.len()
                )));
            }
            let rows = props
                .get("rows")
                .and_then(|r| r.as_array())
                .ok_or_else(|| ApplyError::InvalidGraph("table.rows required".into()))?;
            if rows.len() > MAX_TABLE_ROWS {
                return Err(ApplyError::InvalidGraph(format!(
                    "table.rows too many: {} > {MAX_TABLE_ROWS}",
                    rows.len()
                )));
            }
            if !n.children.is_empty() {
                return Err(ApplyError::InvalidGraph(
                    "table cannot have children".into(),
                ));
            }
        }
        NodeType::Empty => {
            if !n.children.is_empty() {
                return Err(ApplyError::InvalidGraph(
                    "empty cannot have children".into(),
                ));
            }
        }
    }
    Ok(())
}

/// Collect all node types present in the graph (for harness / GET summary).
pub fn collect_node_types(g: &SceneGraph) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(n: &Node, out: &mut Vec<String>) {
        out.push(n.node_type.clone());
        for c in &n.children {
            walk(c, out);
        }
    }
    walk(&g.root, &mut out);
    out
}

/// FULL fixture: one region with every primary content type as children.
pub fn graph_full_fixture(scene_id: &str) -> Result<SceneGraph, ApplyError> {
    let g = SceneGraph {
        schema: GRAPH_SCHEMA.into(),
        scene_id: scene_id.into(),
        rev: 1,
        title: "Live View FULL fixture".into(),
        task_id: Some("task_full".into()),
        layout: "single".into(),
        root: Node {
            id: "root".into(),
            node_type: "region".into(),
            slot: Some("main".into()),
            props: None,
            children: vec![
                Node {
                    id: "n_table".into(),
                    node_type: "table".into(),
                    slot: None,
                    props: Some(serde_json::json!({
                        "columns": ["id", "name"],
                        "rows": [["R1", "alpha"], ["R2", "beta"]],
                        "row_ids": ["R1", "R2"]
                    })),
                    children: vec![],
                },
                Node {
                    id: "n_md".into(),
                    node_type: "markdown".into(),
                    slot: None,
                    props: Some(serde_json::json!({"content": "## Hello\nfixture markdown"})),
                    children: vec![],
                },
                Node {
                    id: "n_text".into(),
                    node_type: "text".into(),
                    slot: None,
                    props: Some(serde_json::json!({"content": "plain text line"})),
                    children: vec![],
                },
                Node {
                    id: "n_doc".into(),
                    node_type: "document".into(),
                    slot: None,
                    props: Some(serde_json::json!({
                        "title": "Spec",
                        "content": "Line 1 of document.\nLine 2 of document.\nMore body for scroll."
                    })),
                    children: vec![],
                },
                Node {
                    id: "n_img".into(),
                    node_type: "image".into(),
                    slot: None,
                    props: Some(serde_json::json!({
                        "path": "/usr/share/pixmaps/debian-logo.png",
                        "alt": "fixture image path"
                    })),
                    children: vec![],
                },
                Node {
                    id: "n_vid".into(),
                    node_type: "video".into(),
                    slot: None,
                    props: Some(serde_json::json!({
                        "path": "/tmp/live-view-fixture.mp4",
                        "label": "fixture video"
                    })),
                    children: vec![],
                },
                Node {
                    id: "n_prog".into(),
                    node_type: "progress".into(),
                    slot: None,
                    props: Some(serde_json::json!({"value": 42.0, "label": "working"})),
                    children: vec![],
                },
                Node {
                    id: "n_diff".into(),
                    node_type: "diff".into(),
                    slot: None,
                    props: Some(serde_json::json!({
                        "left": "old line",
                        "right": "new line"
                    })),
                    children: vec![],
                },
                Node {
                    id: "n_ask".into(),
                    node_type: "ask_bar".into(),
                    slot: None,
                    props: Some(serde_json::json!({
                        "prompt": "Approve this change?",
                        "confirm_label": "Approve",
                        "cancel_label": "Reject"
                    })),
                    children: vec![],
                },
            ],
        },
    };
    validate_graph(&g)?;
    Ok(g)
}

/// Apply patch ops; bumps rev by 1 on success. Checks base_rev if provided.
pub fn apply_patch(
    graph: &mut SceneGraph,
    ops: &[PatchOp],
    base_rev: Option<u64>,
) -> Result<(), ApplyError> {
    if let Some(base) = base_rev {
        if base != graph.rev {
            return Err(ApplyError::RevConflict {
                base,
                current: graph.rev,
            });
        }
    }
    for op in ops {
        match op.op.as_str() {
            "set_title" => {
                let title = op
                    .title
                    .as_ref()
                    .ok_or_else(|| ApplyError::MissingField("title".into()))?;
                graph.title = title.clone();
            }
            "replace_node" => {
                let id = op
                    .id
                    .as_ref()
                    .ok_or_else(|| ApplyError::MissingField("id".into()))?;
                let node = op
                    .node
                    .as_ref()
                    .ok_or_else(|| ApplyError::MissingField("node".into()))?
                    .clone();
                validate_node(&node, false)?;
                if !replace_node_by_id(&mut graph.root, id, node) {
                    return Err(ApplyError::NodeNotFound(id.clone()));
                }
            }
            "replace_root_children" => {
                let node = op
                    .node
                    .as_ref()
                    .ok_or_else(|| ApplyError::MissingField("node".into()))?;
                // node is region with children OR single leaf becomes sole child
                if node.node_type == "region" {
                    for c in &node.children {
                        validate_node(c, false)?;
                    }
                    graph.root.children = node.children.clone();
                } else {
                    validate_node(node, false)?;
                    graph.root.children = vec![node.clone()];
                }
            }
            other => return Err(ApplyError::UnknownOp(other.into())),
        }
    }
    graph.rev = graph.rev.saturating_add(1);
    validate_graph(graph)?;
    Ok(())
}

fn replace_node_by_id(root: &mut Node, id: &str, replacement: Node) -> bool {
    if root.id == id {
        *root = replacement;
        return true;
    }
    for child in &mut root.children {
        if replace_node_by_id(child, id, replacement.clone()) {
            return true;
        }
    }
    false
}

/// Build a simple single-region scene with one table child.
pub fn graph_with_table(
    scene_id: &str,
    title: &str,
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    task_id: Option<String>,
) -> Result<SceneGraph, ApplyError> {
    let g = SceneGraph {
        schema: GRAPH_SCHEMA.into(),
        scene_id: scene_id.into(),
        rev: 1,
        title: title.into(),
        task_id,
        layout: "single".into(),
        root: Node {
            id: "root".into(),
            node_type: "region".into(),
            slot: Some("main".into()),
            props: None,
            children: vec![Node {
                id: "main_table".into(),
                node_type: "table".into(),
                slot: None,
                props: Some(serde_json::json!({
                    "columns": columns,
                    "rows": rows,
                })),
                children: vec![],
            }],
        },
    };
    validate_graph(&g)?;
    Ok(g)
}

/// Build single-region scene with one markdown child.
pub fn graph_with_markdown(
    scene_id: &str,
    title: &str,
    content: &str,
    task_id: Option<String>,
) -> Result<SceneGraph, ApplyError> {
    let g = SceneGraph {
        schema: GRAPH_SCHEMA.into(),
        scene_id: scene_id.into(),
        rev: 1,
        title: title.into(),
        task_id,
        layout: "single".into(),
        root: Node {
            id: "root".into(),
            node_type: "region".into(),
            slot: Some("main".into()),
            props: None,
            children: vec![Node {
                id: "main_md".into(),
                node_type: "markdown".into(),
                slot: None,
                props: Some(serde_json::json!({ "content": content })),
                children: vec![],
            }],
        },
    };
    validate_graph(&g)?;
    Ok(g)
}

/// Convenience: one or more document nodes from path/content (no hand-written graph.json).
pub fn graph_with_documents(
    scene_id: &str,
    title: &str,
    docs: Vec<(String, Option<String>, Option<String>)>, // (title, content, path)
    task_id: Option<String>,
) -> Result<SceneGraph, ApplyError> {
    if docs.is_empty() {
        return Err(ApplyError::InvalidGraph("documents list empty".into()));
    }
    let mut children = Vec::new();
    for (i, (doc_title, content, path)) in docs.into_iter().enumerate() {
        let mut props = serde_json::Map::new();
        props.insert("title".into(), serde_json::json!(doc_title));
        if let Some(c) = content.filter(|s| !s.is_empty()) {
            props.insert("content".into(), serde_json::json!(c));
        }
        if let Some(p) = path.filter(|s| !s.is_empty()) {
            props.insert("path".into(), serde_json::json!(p));
        }
        if !props.contains_key("content") && !props.contains_key("path") {
            return Err(ApplyError::InvalidGraph(
                "each document needs content or path".into(),
            ));
        }
        children.push(Node {
            id: format!("doc_{i}"),
            node_type: "document".into(),
            slot: None,
            props: Some(serde_json::Value::Object(props)),
            children: vec![],
        });
    }
    let g = SceneGraph {
        schema: GRAPH_SCHEMA.into(),
        scene_id: scene_id.into(),
        rev: 1,
        title: title.into(),
        task_id,
        layout: "single".into(),
        root: Node {
            id: "root".into(),
            node_type: "region".into(),
            slot: Some("main".into()),
            props: None,
            children,
        },
    };
    validate_graph(&g)?;
    Ok(g)
}

/// Build scene with optional document + in-viewport video (FULL media path; no external player).
///
/// Used by `view.set_scene` convenience so agents need not hand-write graph.json.
pub fn graph_with_video(
    scene_id: &str,
    title: &str,
    video_path: &str,
    video_label: Option<&str>,
    doc_title: Option<&str>,
    doc_content: Option<&str>,
    task_id: Option<String>,
) -> Result<SceneGraph, ApplyError> {
    let mut children = Vec::new();
    if let Some(body) = doc_content.filter(|s| !s.is_empty()) {
        children.push(Node {
            id: "main_doc".into(),
            node_type: "document".into(),
            slot: None,
            props: Some(serde_json::json!({
                "title": doc_title.unwrap_or("Document"),
                "content": body,
            })),
            children: vec![],
        });
    }
    children.push(Node {
        id: "main_video".into(),
        node_type: "video".into(),
        slot: None,
        props: Some(serde_json::json!({
            "path": video_path,
            "label": video_label.unwrap_or("video"),
        })),
        children: vec![],
    });
    let g = SceneGraph {
        schema: GRAPH_SCHEMA.into(),
        scene_id: scene_id.into(),
        rev: 1,
        title: title.into(),
        task_id,
        layout: "single".into(),
        root: Node {
            id: "root".into(),
            node_type: "region".into(),
            slot: Some("main".into()),
            props: None,
            children,
        },
    };
    validate_graph(&g)?;
    Ok(g)
}

/// Sanitize graph rev for UI/agent mistakes (e.g. unix timestamp used as rev).
pub fn normalize_scene_rev(rev: u64) -> u64 {
    // Human-scale revs only; timestamps (≈1.7e9) get reset so Inspector is readable.
    if rev == 0 || rev > 1_000_000 {
        1
    } else {
        rev
    }
}

/// First content node type under root (for assertions / harness).
pub fn primary_content_type(g: &SceneGraph) -> Option<&str> {
    g.root.children.first().map(|c| c.node_type.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_table_and_patch_to_markdown_bumps_rev() {
        let mut g = graph_with_table(
            "scn_test",
            "待审批",
            vec!["id".into(), "amount".into(), "status".into()],
            vec![
                vec!["A-01".into(), "1200".into(), "pending".into()],
                vec!["A-02".into(), "800".into(), "pending".into()],
            ],
            Some("task_demo".into()),
        )
        .unwrap();
        assert_eq!(g.rev, 1);
        assert_eq!(primary_content_type(&g), Some("table"));

        let ops = vec![PatchOp {
            op: "replace_node".into(),
            id: Some("main_table".into()),
            node: Some(Node {
                id: "main_md".into(),
                node_type: "markdown".into(),
                slot: None,
                props: Some(serde_json::json!({
                    "content": "## 审批详情 A-01\n\n金额: 1200\n状态: pending"
                })),
                children: vec![],
            }),
            title: None,
        }, PatchOp {
            op: "set_title".into(),
            id: None,
            node: None,
            title: Some("审批详情 A-01".into()),
        }];
        apply_patch(&mut g, &ops, Some(1)).unwrap();
        assert_eq!(g.rev, 2);
        assert_eq!(g.title, "审批详情 A-01");
        assert_eq!(primary_content_type(&g), Some("markdown"));
    }

    #[test]
    fn rev_conflict_detected() {
        let mut g = empty_idle_graph("scn_x");
        let err = apply_patch(
            &mut g,
            &[PatchOp {
                op: "set_title".into(),
                id: None,
                node: None,
                title: Some("x".into()),
            }],
            Some(99),
        )
        .unwrap_err();
        match err {
            ApplyError::RevConflict { base, current } => {
                assert_eq!(base, 99);
                assert_eq!(current, 1);
            }
            other => panic!("unexpected {other}"),
        }
    }

    #[test]
    fn unknown_node_type_degrades_without_crash() {
        let mut g = empty_idle_graph("scn_y");
        apply_patch(
            &mut g,
            &[PatchOp {
                op: "replace_node".into(),
                id: Some("idle".into()),
                node: Some(Node {
                    id: "future".into(),
                    node_type: "webview".into(),
                    slot: None,
                    props: Some(serde_json::json!({"note": "unknown ok"})),
                    children: vec![],
                }),
                title: None,
            }],
            Some(1),
        )
        .expect("unknown type must degrade, not hard-fail");
        assert_eq!(g.rev, 2);
        assert_eq!(primary_content_type(&g), Some("webview"));
    }

    #[test]
    fn full_fixture_all_primary_types_validate() {
        let g = graph_full_fixture("scn_full").unwrap();
        let types = collect_node_types(&g);
        for need in [
            "region",
            "table",
            "markdown",
            "text",
            "document",
            "image",
            "video",
            "progress",
            "diff",
            "ask_bar",
        ] {
            assert!(
                types.iter().any(|t| t == need),
                "missing type {need} in {types:?}"
            );
        }
        // patch progress value
        let mut g = g;
        apply_patch(
            &mut g,
            &[PatchOp {
                op: "replace_node".into(),
                id: Some("n_prog".into()),
                node: Some(Node {
                    id: "n_prog".into(),
                    node_type: "progress".into(),
                    slot: None,
                    props: Some(serde_json::json!({"value": 88.0, "label": "almost"})),
                    children: vec![],
                }),
                title: None,
            }],
            Some(1),
        )
        .unwrap();
        assert_eq!(g.rev, 2);
    }

    #[test]
    fn document_requires_content_or_path() {
        let bad = SceneGraph {
            schema: GRAPH_SCHEMA.into(),
            scene_id: "scn_d".into(),
            rev: 1,
            title: "t".into(),
            task_id: None,
            layout: "single".into(),
            root: Node {
                id: "root".into(),
                node_type: "region".into(),
                slot: Some("main".into()),
                props: None,
                children: vec![Node {
                    id: "d".into(),
                    node_type: "document".into(),
                    slot: None,
                    props: Some(serde_json::json!({})),
                    children: vec![],
                }],
            },
        };
        assert!(validate_graph(&bad).is_err());
    }
}
