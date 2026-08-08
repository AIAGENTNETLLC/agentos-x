//! Live View Runtime (FULL): scene graph + durable store + agent tools path.
//!
//! Product model (design v2): L2 Live View is the human main screen.
//! World truth stays in L0 cores; this module only holds the view scene graph.
//! Node set includes document/image/video/progress/diff/ask_bar (one-shot FULL).

pub mod scene;
pub mod store;

pub use scene::{
    collect_node_types, empty_idle_graph, graph_full_fixture, graph_with_markdown,
    graph_with_table, primary_content_type, validate_graph, ApplyError, Node, NodeType, PatchOp,
    SceneGraph,
};
pub use store::{ActiveSnapshot, LiveViewStore, LiveViewStoreError};
