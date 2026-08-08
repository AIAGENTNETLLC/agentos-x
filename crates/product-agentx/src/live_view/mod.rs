//! Live View Runtime (Phase A): scene graph + durable store + agent tools path.
//!
//! Product model (design v2): L2 Live View is the human main screen.
//! World truth stays in L0 cores; this module only holds the view scene graph.

pub mod scene;
pub mod store;

pub use scene::{
    empty_idle_graph, validate_graph, ApplyError, Node, NodeType, PatchOp, SceneGraph,
};
pub use store::{ActiveSnapshot, LiveViewStore, LiveViewStoreError};
