//! Durable Live View store under `$storage/live_view/`.

use super::scene::{
    apply_patch, empty_idle_graph, validate_graph, ApplyError, Node, PatchOp, SceneGraph,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, thiserror::Error)]
pub enum LiveViewStoreError {
    #[error("io: {0}")]
    Io(String),
    #[error("serialize: {0}")]
    Serialize(String),
    #[error("apply: {0}")]
    Apply(#[from] ApplyError),
    #[error("not found: {0}")]
    NotFound(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveSnapshot {
    pub scene_id: String,
    pub rev: u64,
    pub updated_at: u64,
    pub graph: SceneGraph,
    /// True if a viewport process has registered recently (best-effort Phase A).
    #[serde(default)]
    pub viewport_attached: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ActiveIndex {
    scene_id: String,
    rev: u64,
    updated_at: u64,
    #[serde(default)]
    viewport_attached: bool,
    #[serde(default)]
    viewport_heartbeat_at: u64,
}

pub struct LiveViewStore {
    root: PathBuf,
}

impl LiveViewStore {
    pub fn open(storage_path: impl Into<PathBuf>) -> Self {
        let root = storage_path.into().join("live_view");
        let _ = fs::create_dir_all(&root);
        let _ = fs::create_dir_all(root.join("scenes"));
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn active_path(&self) -> PathBuf {
        self.root.join("active.json")
    }

    fn scene_dir(&self, scene_id: &str) -> PathBuf {
        self.root.join("scenes").join(scene_id)
    }

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn write_json(path: &Path, v: &impl Serialize) -> Result<(), LiveViewStoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| LiveViewStoreError::Io(e.to_string()))?;
        }
        let raw = serde_json::to_vec_pretty(v)
            .map_err(|e| LiveViewStoreError::Serialize(e.to_string()))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, raw).map_err(|e| LiveViewStoreError::Io(e.to_string()))?;
        fs::rename(&tmp, path).map_err(|e| LiveViewStoreError::Io(e.to_string()))?;
        Ok(())
    }

    fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, LiveViewStoreError> {
        let raw = fs::read_to_string(path).map_err(|e| LiveViewStoreError::Io(e.to_string()))?;
        serde_json::from_str(&raw).map_err(|e| LiveViewStoreError::Serialize(e.to_string()))
    }

    fn persist_graph(&self, g: &SceneGraph) -> Result<(), LiveViewStoreError> {
        validate_graph(g)?;
        let dir = self.scene_dir(&g.scene_id);
        fs::create_dir_all(&dir).map_err(|e| LiveViewStoreError::Io(e.to_string()))?;
        Self::write_json(&dir.join("graph.json"), g)?;
        let meta = serde_json::json!({
            "scene_id": g.scene_id,
            "rev": g.rev,
            "title": g.title,
            "task_id": g.task_id,
            "updated_at": Self::now(),
        });
        Self::write_json(&dir.join("meta.json"), &meta)?;
        let idx = ActiveIndex {
            scene_id: g.scene_id.clone(),
            rev: g.rev,
            updated_at: Self::now(),
            viewport_attached: self.viewport_attached_flag(),
            viewport_heartbeat_at: self.viewport_heartbeat(),
        };
        Self::write_json(&self.active_path(), &idx)?;
        // notify file for simple pollers / scripts
        let _ = fs::write(
            self.root.join("last_event.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "type": "live_view.updated",
                "scene_id": g.scene_id,
                "rev": g.rev,
                "mode": "full",
                "updated_at": idx.updated_at,
            }))
            .unwrap_or_default(),
        );
        Ok(())
    }

    fn viewport_attached_flag(&self) -> bool {
        let hb = self.viewport_heartbeat();
        if hb == 0 {
            return false;
        }
        Self::now().saturating_sub(hb) <= 30
    }

    fn viewport_heartbeat(&self) -> u64 {
        self.active_path()
            .exists()
            .then(|| Self::read_json::<ActiveIndex>(&self.active_path()).ok())
            .flatten()
            .map(|a| a.viewport_heartbeat_at)
            .unwrap_or(0)
    }

    pub fn heartbeat_viewport(&self) -> Result<(), LiveViewStoreError> {
        let mut idx = if self.active_path().exists() {
            Self::read_json::<ActiveIndex>(&self.active_path())?
        } else {
            let g = empty_idle_graph("scn_idle");
            self.persist_graph(&g)?;
            Self::read_json::<ActiveIndex>(&self.active_path())?
        };
        idx.viewport_attached = true;
        idx.viewport_heartbeat_at = Self::now();
        Self::write_json(&self.active_path(), &idx)
    }

    pub fn load_graph(&self, scene_id: &str) -> Result<SceneGraph, LiveViewStoreError> {
        let path = self.scene_dir(scene_id).join("graph.json");
        if !path.is_file() {
            return Err(LiveViewStoreError::NotFound(scene_id.into()));
        }
        let g: SceneGraph = Self::read_json(&path)?;
        validate_graph(&g)?;
        Ok(g)
    }

    pub fn active(&self) -> Result<ActiveSnapshot, LiveViewStoreError> {
        if !self.active_path().is_file() {
            let g = empty_idle_graph("scn_idle");
            self.persist_graph(&g)?;
        }
        let idx: ActiveIndex = Self::read_json(&self.active_path())?;
        let graph = self.load_graph(&idx.scene_id)?;
        Ok(ActiveSnapshot {
            scene_id: idx.scene_id,
            rev: graph.rev,
            updated_at: idx.updated_at,
            viewport_attached: Self::now().saturating_sub(idx.viewport_heartbeat_at) <= 30
                && idx.viewport_heartbeat_at > 0,
            graph,
        })
    }

    pub fn set_scene(&self, mut graph: SceneGraph) -> Result<ActiveSnapshot, LiveViewStoreError> {
        // Sanitize agent mistakes (unix-timestamp revs break UI readability).
        graph.rev = super::scene::normalize_scene_rev(graph.rev);
        validate_graph(&graph)?;
        self.persist_graph(&graph)?;
        self.active()
    }

    pub fn set_scene_from_value(
        &self,
        value: serde_json::Value,
    ) -> Result<ActiveSnapshot, LiveViewStoreError> {
        let mut graph: SceneGraph = serde_json::from_value(value)
            .map_err(|e| LiveViewStoreError::Serialize(e.to_string()))?;
        if graph.schema.is_empty() {
            graph.schema = super::scene::GRAPH_SCHEMA.into();
        }
        if graph.rev == 0 {
            graph.rev = 1;
        }
        self.set_scene(graph)
    }

    pub fn patch(
        &self,
        scene_id: Option<&str>,
        ops: &[PatchOp],
        base_rev: Option<u64>,
    ) -> Result<ActiveSnapshot, LiveViewStoreError> {
        let mut snap = self.active()?;
        let sid = scene_id.unwrap_or(snap.scene_id.as_str());
        let mut graph = if sid == snap.scene_id {
            snap.graph
        } else {
            self.load_graph(sid)?
        };
        apply_patch(&mut graph, ops, base_rev)?;
        self.persist_graph(&graph)?;
        snap = self.active()?;
        Ok(snap)
    }

    pub fn clear(&self) -> Result<ActiveSnapshot, LiveViewStoreError> {
        let g = empty_idle_graph("scn_idle");
        self.set_scene(g)
    }

    pub fn ensure_ready(&self) -> Result<ActiveSnapshot, LiveViewStoreError> {
        self.active()
    }

    /// Record interaction (select_row / ask_*) to last_interaction.json (shipped path).
    pub fn record_interaction(
        &self,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, LiveViewStoreError> {
        let path = self.root.join("last_interaction.json");
        let received_at = Self::now();
        let payload = serde_json::json!({
            "received_at": received_at,
            "body": body,
        });
        Self::write_json(&path, &payload)?;
        Ok(payload)
    }

    pub fn last_interaction(&self) -> Result<Option<serde_json::Value>, LiveViewStoreError> {
        let path = self.root.join("last_interaction.json");
        if !path.is_file() {
            return Ok(None);
        }
        Ok(Some(Self::read_json(&path)?))
    }

    /// Convenience: after select_row, patch primary table → document detail (shipped loop helper).
    pub fn apply_select_row_to_document(
        &self,
        row_id: &str,
        detail_title: &str,
        detail_body: &str,
    ) -> Result<ActiveSnapshot, LiveViewStoreError> {
        let snap = self.active()?;
        let primary_id = snap
            .graph
            .root
            .children
            .first()
            .map(|c| c.id.clone())
            .unwrap_or_else(|| "main_table".into());
        let ops = vec![
            PatchOp {
                op: "replace_node".into(),
                id: Some(primary_id),
                node: Some(crate::live_view::scene::Node {
                    id: "main_doc".into(),
                    node_type: "document".into(),
                    slot: None,
                    props: Some(serde_json::json!({
                        "title": detail_title,
                        "content": format!("# {detail_title}\n\nrow: {row_id}\n\n{detail_body}")
                    })),
                    children: vec![],
                }),
                title: None,
            },
            PatchOp {
                op: "set_title".into(),
                id: None,
                node: None,
                title: Some(detail_title.into()),
            },
        ];
        self.patch(None, &ops, Some(snap.rev))
    }

    /// Place ask_bar as last child of root region.
    pub fn place_ask_bar(
        &self,
        prompt: &str,
    ) -> Result<ActiveSnapshot, LiveViewStoreError> {
        let mut snap = self.active()?;
        let mut graph = snap.graph;
        graph.root.children.push(Node {
            id: "ask_main".into(),
            node_type: "ask_bar".into(),
            slot: None,
            props: Some(serde_json::json!({
                "prompt": prompt,
                "confirm_label": "Confirm",
                "cancel_label": "Cancel"
            })),
            children: vec![],
        });
        // Use apply_patch path via set_title no-op style: re-set whole graph with bumped rev
        graph.rev = graph.rev.saturating_add(1);
        validate_graph(&graph)?;
        self.persist_graph(&graph)?;
        self.active()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_view::scene::{graph_with_markdown, graph_with_table, primary_content_type};

    #[test]
    fn durable_set_scene_patch_get_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "live_view_store_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let store = LiveViewStore::open(&dir);

        let g = graph_with_table(
            "scn_harness",
            "待审批",
            vec!["id".into(), "amount".into(), "status".into()],
            vec![vec!["A-01".into(), "1200".into(), "pending".into()]],
            Some("task_h".into()),
        )
        .unwrap();
        let s1 = store.set_scene(g).unwrap();
        assert_eq!(s1.rev, 1);
        assert_eq!(primary_content_type(&s1.graph), Some("table"));

        let s2 = store
            .patch(
                None,
                &[PatchOp {
                    op: "replace_node".into(),
                    id: Some("main_table".into()),
                    node: Some(crate::live_view::scene::Node {
                        id: "main_md".into(),
                        node_type: "markdown".into(),
                        slot: None,
                        props: Some(serde_json::json!({
                            "content": "## 详情 A-01\n金额 1200"
                        })),
                        children: vec![],
                    }),
                    title: None,
                }],
                Some(1),
            )
            .unwrap();
        assert_eq!(s2.rev, 2);
        assert_eq!(primary_content_type(&s2.graph), Some("markdown"));

        // reopen
        let store2 = LiveViewStore::open(&dir);
        let s3 = store2.active().unwrap();
        assert_eq!(s3.rev, 2);
        assert_eq!(s3.scene_id, "scn_harness");
        assert_eq!(primary_content_type(&s3.graph), Some("markdown"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn markdown_scene_sets_ok() {
        let dir = std::env::temp_dir().join(format!("live_view_md_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = LiveViewStore::open(&dir);
        let g = graph_with_markdown("scn_m", "说明", "# hello", None).unwrap();
        let s = store.set_scene(g).unwrap();
        assert_eq!(primary_content_type(&s.graph), Some("markdown"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn full_fixture_set_reload_and_select_row_to_document() {
        use crate::live_view::scene::{collect_node_types, graph_full_fixture};
        let dir = std::env::temp_dir().join(format!("live_view_full_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = LiveViewStore::open(&dir);
        let g = graph_full_fixture("scn_full").unwrap();
        let s1 = store.set_scene(g).unwrap();
        assert_eq!(s1.rev, 1);
        let types = collect_node_types(&s1.graph);
        for need in ["document", "image", "video", "progress", "ask_bar"] {
            assert!(types.iter().any(|t| t == need), "missing {need}");
        }
        // reopen
        let store2 = LiveViewStore::open(&dir);
        let s2 = store2.active().unwrap();
        assert_eq!(s2.rev, 1);
        assert!(collect_node_types(&s2.graph).iter().any(|t| t == "video"));

        // interaction record
        store2
            .record_interaction(&serde_json::json!({
                "kind": "select_row",
                "target": "R1"
            }))
            .unwrap();
        let li = store2.last_interaction().unwrap().expect("interaction");
        assert_eq!(li["body"]["kind"], "select_row");

        // table→document loop helper
        let g_table = graph_with_table(
            "scn_loop",
            "list",
            vec!["id".into()],
            vec![vec!["R1".into()]],
            None,
        )
        .unwrap();
        store2.set_scene(g_table).unwrap();
        let after = store2
            .apply_select_row_to_document("R1", "Detail R1", "body text")
            .unwrap();
        assert_eq!(primary_content_type(&after.graph), Some("document"));
        assert!(after.rev >= 2);

        // progress multi-patch
        let mut rev = after.rev;
        for v in [10.0_f64, 50.0, 100.0] {
            let s = store2
                .patch(
                    None,
                    &[PatchOp {
                        op: "replace_root_children".into(),
                        id: None,
                        node: Some(crate::live_view::scene::Node {
                            id: "root".into(),
                            node_type: "region".into(),
                            slot: Some("main".into()),
                            props: None,
                            children: vec![crate::live_view::scene::Node {
                                id: "p".into(),
                                node_type: "progress".into(),
                                slot: None,
                                props: Some(serde_json::json!({"value": v, "label": "job"})),
                                children: vec![],
                            }],
                        }),
                        title: None,
                    }],
                    Some(rev),
                )
                .unwrap();
            rev = s.rev;
            assert_eq!(primary_content_type(&s.graph), Some("progress"));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// Phase A list→detail harness. When LIVE_VIEW_SMOKE_OUT is set, writes scene JSON snapshots.
    #[test]
    fn live_view_phase_a_harness() {
        use crate::live_view::scene::PatchOp;
        let out = std::env::var("LIVE_VIEW_SMOKE_OUT").ok();
        let dir = if let Some(ref o) = out {
            let p = PathBuf::from(o).join("agentx-home");
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            p
        } else {
            let p = std::env::temp_dir().join(format!("live_view_harness_{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            p
        };
        let store = LiveViewStore::open(&dir);

        // Fixture approximates Office approval list (no Office GUI / no HTTP to office-suite-api).
        let list = graph_with_table(
            "scn_office_demo",
            "待审批",
            vec!["id".into(), "amount".into(), "status".into()],
            vec![
                vec!["A-01".into(), "1200".into(), "pending".into()],
                vec!["A-02".into(), "800".into(), "pending".into()],
            ],
            Some("task_office_list".into()),
        )
        .unwrap();
        let before = store.set_scene(list).unwrap();
        assert_eq!(before.rev, 1);
        assert_eq!(primary_content_type(&before.graph), Some("table"));

        let after = store
            .patch(
                None,
                &[
                    PatchOp {
                        op: "replace_node".into(),
                        id: Some("main_table".into()),
                        node: Some(crate::live_view::scene::Node {
                            id: "main_md".into(),
                            node_type: "markdown".into(),
                            slot: None,
                            props: Some(serde_json::json!({
                                "content": "## 审批详情 A-01\n\n- 金额: 1200\n- 状态: pending\n- 来源: Office L0 fixture (list→detail)"
                            })),
                            children: vec![],
                        }),
                        title: None,
                    },
                    PatchOp {
                        op: "set_title".into(),
                        id: None,
                        node: None,
                        title: Some("审批详情 A-01".into()),
                    },
                ],
                Some(1),
            )
            .unwrap();
        assert_eq!(after.rev, 2);
        assert_eq!(primary_content_type(&after.graph), Some("markdown"));

        if let Some(ref out_path) = out {
            let o = PathBuf::from(out_path);
            fs::create_dir_all(&o).unwrap();
            fs::write(
                o.join("scene-before.json"),
                serde_json::to_vec_pretty(&before).unwrap(),
            )
            .unwrap();
            fs::write(
                o.join("scene-after.json"),
                serde_json::to_vec_pretty(&after).unwrap(),
            )
            .unwrap();
            fs::write(
                o.join("graph-before.json"),
                serde_json::to_vec_pretty(&before.graph).unwrap(),
            )
            .unwrap();
            fs::write(
                o.join("graph-after.json"),
                serde_json::to_vec_pretty(&after.graph).unwrap(),
            )
            .unwrap();
        } else {
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
