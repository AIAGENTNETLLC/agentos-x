//! Durable Live View store under `$storage/live_view/`.

use super::scene::{
    apply_patch, empty_idle_graph, validate_graph, ApplyError, PatchOp, SceneGraph,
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
        if graph.rev == 0 {
            graph.rev = 1;
        }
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
