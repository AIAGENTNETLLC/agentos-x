//! T5 OS 原生对象模型——把记忆/知识/技能/能力统一成 agent-native OS 一等对象 + handle 模型。
//!
//! 类比 Unix everything-is-a-file → AgentX everything-is-an-agent-native-object。
//! 纯数据/策略层：禁 fs / process / reqwest。时钟由调用方注入，内部不调 now()。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// 对象种类：agent-native OS 支持的一等公民对象类型。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectKind {
    Memory,
    Knowledge,
    Skill,
    Capability,
    Service,
    Tool,
    Agent,
}

/// 类型化引用（类比文件描述符 fd）：指向 OS 对象的不透明句柄。
///
/// `id` 全局唯一（调用方负责生成，推荐 UUIDv4）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ObjectHandle {
    pub id: String,
    pub kind: ObjectKind,
}

/// 对象元数据：描述一个 agent-native OS 对象的完整静态属性。
///
/// `created_at_ms` 由调用方注入（Unix epoch ms），内部不调系统时钟。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectMetadata {
    pub handle: ObjectHandle,
    pub name: String,
    /// 拥有者 principal（安全：谁拥有此对象）。None = 系统级无主对象。
    pub owner_principal: Option<String>,
    pub tags: Vec<String>,
    /// 创建时间戳（Unix epoch ms），由调用方注入·不在内部调 now()。
    pub created_at_ms: u64,
}

/// agent-native OS 对象 trait：所有一等对象必须实现。
pub trait AgentObject {
    fn handle(&self) -> &ObjectHandle;
    fn metadata(&self) -> &ObjectMetadata;
}

/// 对象注册表：agent-native OS 对象的中央目录（类比 VFS inode 表）。
///
/// 内部按 `id` 索引，BTreeMap 保证确定性迭代顺序（有助于测试与审计）。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ObjectRegistry {
    objects: BTreeMap<String, ObjectMetadata>,
}

impl ObjectRegistry {
    /// 创建空注册表。
    pub fn new() -> Self {
        Self {
            objects: BTreeMap::new(),
        }
    }

    /// 登记对象元数据，返回其句柄。
    ///
    /// 若 `id` 已存在，覆盖旧条目并返回新 handle（幂等覆盖语义）。
    pub fn register(&mut self, meta: ObjectMetadata) -> ObjectHandle {
        let handle = meta.handle.clone();
        self.objects.insert(handle.id.clone(), meta);
        handle
    }

    /// 按 handle 查询元数据（精确匹配 id + kind）。
    pub fn get(&self, handle: &ObjectHandle) -> Option<&ObjectMetadata> {
        self.objects.get(&handle.id).filter(|m| m.handle.kind == handle.kind)
    }

    /// 按 id 解析元数据（类比 open by path），不校验 kind。
    pub fn resolve(&self, id: &str) -> Option<&ObjectMetadata> {
        self.objects.get(id)
    }

    /// 按 kind 列举所有对象（确定性顺序）。
    pub fn list_by_kind(&self, kind: ObjectKind) -> Vec<&ObjectMetadata> {
        self.objects
            .values()
            .filter(|m| m.handle.kind == kind)
            .collect()
    }

    /// 按 owner_principal 列举所有对象（确定性顺序）。
    pub fn list_by_owner(&self, principal: &str) -> Vec<&ObjectMetadata> {
        self.objects
            .values()
            .filter(|m| m.owner_principal.as_deref() == Some(principal))
            .collect()
    }

    /// 移除对象。返回 true = 删除成功；false = id 不存在。
    pub fn remove(&mut self, handle: &ObjectHandle) -> bool {
        self.objects.remove(&handle.id).is_some()
    }

    /// 注册表中对象数量。
    pub fn len(&self) -> usize {
        self.objects.len()
    }

    /// 注册表是否为空。
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
}

// ─── 单元测试 ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn make_meta(id: &str, kind: ObjectKind, name: &str, owner: Option<&str>) -> ObjectMetadata {
        ObjectMetadata {
            handle: ObjectHandle { id: id.to_string(), kind },
            name: name.to_string(),
            owner_principal: owner.map(|s| s.to_string()),
            tags: vec!["test".to_string()],
            created_at_ms: 1_700_000_000_000,
        }
    }

    // T1: register 返回正确 handle
    #[test]
    fn register_returns_handle() {
        let mut reg = ObjectRegistry::new();
        let meta = make_meta("obj-1", ObjectKind::Memory, "working_mem", Some("agent-a"));
        let handle = reg.register(meta);
        assert_eq!(handle.id, "obj-1");
        assert_eq!(handle.kind, ObjectKind::Memory);
    }

    // T2: get 精确匹配 kind
    #[test]
    fn get_by_handle_returns_metadata() {
        let mut reg = ObjectRegistry::new();
        let meta = make_meta("obj-2", ObjectKind::Skill, "code_review", Some("agent-b"));
        let handle = reg.register(meta);
        let found = reg.get(&handle).expect("must find registered object");
        assert_eq!(found.name, "code_review");
    }

    // T3: get 错误 kind 返回 None（handle 类型安全）
    #[test]
    fn get_wrong_kind_returns_none() {
        let mut reg = ObjectRegistry::new();
        let meta = make_meta("obj-3", ObjectKind::Tool, "bash_tool", None);
        reg.register(meta);
        let wrong_handle = ObjectHandle { id: "obj-3".to_string(), kind: ObjectKind::Skill };
        assert!(reg.get(&wrong_handle).is_none());
    }

    // T4: resolve 按 id 不校验 kind
    #[test]
    fn resolve_by_id_ignores_kind() {
        let mut reg = ObjectRegistry::new();
        let meta = make_meta("obj-4", ObjectKind::Knowledge, "product_spec", Some("agent-c"));
        reg.register(meta);
        let found = reg.resolve("obj-4").expect("must resolve by id");
        assert_eq!(found.handle.kind, ObjectKind::Knowledge);
    }

    // T5: list_by_kind 只返回匹配种类
    #[test]
    fn list_by_kind_filters_correctly() {
        let mut reg = ObjectRegistry::new();
        reg.register(make_meta("k1", ObjectKind::Capability, "web_fetch", Some("agent-a")));
        reg.register(make_meta("k2", ObjectKind::Capability, "db_query", Some("agent-a")));
        reg.register(make_meta("k3", ObjectKind::Tool, "jq", Some("agent-a")));

        let caps = reg.list_by_kind(ObjectKind::Capability);
        assert_eq!(caps.len(), 2);
        let tools = reg.list_by_kind(ObjectKind::Tool);
        assert_eq!(tools.len(), 1);
        let agents = reg.list_by_kind(ObjectKind::Agent);
        assert!(agents.is_empty());
    }

    // T6: list_by_owner 只返回匹配 principal
    #[test]
    fn list_by_owner_filters_correctly() {
        let mut reg = ObjectRegistry::new();
        reg.register(make_meta("o1", ObjectKind::Memory, "mem1", Some("agent-a")));
        reg.register(make_meta("o2", ObjectKind::Skill, "skill1", Some("agent-b")));
        reg.register(make_meta("o3", ObjectKind::Knowledge, "know1", Some("agent-a")));
        reg.register(make_meta("o4", ObjectKind::Tool, "tool1", None));

        let a_objs = reg.list_by_owner("agent-a");
        assert_eq!(a_objs.len(), 2);
        let b_objs = reg.list_by_owner("agent-b");
        assert_eq!(b_objs.len(), 1);
        let nobody = reg.list_by_owner("nobody");
        assert!(nobody.is_empty());
    }

    // T7: remove 删除存在的对象返回 true，再次删除返回 false
    #[test]
    fn remove_returns_correct_bool() {
        let mut reg = ObjectRegistry::new();
        let meta = make_meta("del-1", ObjectKind::Service, "svc", Some("agent-x"));
        let handle = reg.register(meta);
        assert_eq!(reg.len(), 1);
        assert!(reg.remove(&handle));
        assert_eq!(reg.len(), 0);
        assert!(!reg.remove(&handle)); // 已删除
    }

    // T8: 重复 id 覆盖（幂等覆盖语义），len 不增长
    #[test]
    fn duplicate_id_overwrites() {
        let mut reg = ObjectRegistry::new();
        reg.register(make_meta("dup", ObjectKind::Agent, "agent_v1", Some("owner-a")));
        reg.register(make_meta("dup", ObjectKind::Agent, "agent_v2", Some("owner-b")));
        assert_eq!(reg.len(), 1);
        let found = reg.resolve("dup").expect("must exist");
        assert_eq!(found.name, "agent_v2");
        assert_eq!(found.owner_principal.as_deref(), Some("owner-b"));
    }

    // T9: resolve 不存在的 id 返回 None
    #[test]
    fn resolve_nonexistent_returns_none() {
        let reg = ObjectRegistry::new();
        assert!(reg.resolve("ghost").is_none());
    }

    // T10: serde 往返序列化正确
    #[test]
    fn serde_round_trip() {
        let mut reg = ObjectRegistry::new();
        reg.register(make_meta("s1", ObjectKind::Memory, "mem", Some("p")));
        let json = serde_json::to_string(&reg).expect("serialize");
        let reg2: ObjectRegistry = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(reg2.len(), 1);
        let found = reg2.resolve("s1").expect("must find");
        assert_eq!(found.name, "mem");
    }
}
