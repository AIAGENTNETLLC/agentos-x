use crate::error::{EdgeError, Result};
use crate::profiles::TagDef;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AclPolicy {
    /// Groups allowed to write (empty + allow_write_without_group=false ⇒ deny all writes).
    #[serde(default)]
    pub write_groups: Vec<String>,
    /// Optional read restriction (empty ⇒ all can read).
    #[serde(default)]
    pub read_groups: Vec<String>,
    /// Tags that must never be written (e.g. estop input).
    #[serde(default)]
    pub deny_write_tags: Vec<String>,
    /// When true, write allowed without actor_group (dev only).
    #[serde(default)]
    pub allow_write_without_group: bool,
}

impl AclPolicy {
    pub fn check_read(&self, actor_group: Option<&str>) -> Result<()> {
        if self.read_groups.is_empty() {
            return Ok(());
        }
        let g = actor_group.unwrap_or("");
        if self
            .read_groups
            .iter()
            .any(|x| x.eq_ignore_ascii_case(g) || x == "*")
        {
            return Ok(());
        }
        Err(EdgeError::AclDenied(format!(
            "read denied for group {:?}",
            actor_group
        )))
    }

    pub fn check_write(&self, tag: &TagDef, actor_group: Option<&str>) -> Result<()> {
        if tag.access.eq_ignore_ascii_case("ro") {
            return Err(EdgeError::AclDenied(format!(
                "tag {} is read-only",
                tag.id
            )));
        }
        if self
            .deny_write_tags
            .iter()
            .any(|t| t.eq_ignore_ascii_case(&tag.id))
        {
            return Err(EdgeError::AclDenied(format!(
                "tag {} is deny-listed for write",
                tag.id
            )));
        }
        if self.allow_write_without_group && actor_group.is_none() {
            return Ok(());
        }
        let g = actor_group.unwrap_or("");
        if g.is_empty() {
            return Err(EdgeError::AclDenied(
                "write requires actor_group (set EDGE_ACTOR_GROUP or args.actor_group)".into(),
            ));
        }
        if self
            .write_groups
            .iter()
            .any(|x| x.eq_ignore_ascii_case(g) || x == "*")
        {
            return Ok(());
        }
        Err(EdgeError::AclDenied(format!(
            "write denied for group {g:?}; allowed={:?}",
            self.write_groups
        )))
    }
}
