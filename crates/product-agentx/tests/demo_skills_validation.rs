//! F7: 验证 examples/skills/ 下所有 demo skill JSON 文件能正确反序列化为 SkillEntity。
//!
//! 任何人编辑 demo skill 文件后跑 cargo test 立刻能检测到 schema drift。

use std::path::PathBuf;

fn demo_skills_dir() -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // 从 crates/product-agentx 上升两级到 AGENT X/，再下到 examples/skills
    p.pop();
    p.pop();
    p.push("examples");
    p.push("skills");
    p
}

#[test]
fn all_demo_skills_deserialize_as_skill_entity() {
    let dir = demo_skills_dir();
    assert!(
        dir.exists(),
        "examples/skills directory must exist at {:?}",
        dir
    );

    let mut found = 0;
    for entry in std::fs::read_dir(&dir).expect("read demo skills dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {:?} failed: {e}", path));
        // 用 SkillEntity 反序列化（验证 schema 兼容）
        let entity: Result<agent_skill::SkillEntity, _> = serde_json::from_str(&content);
        assert!(
            entity.is_ok(),
            "{:?} failed to deserialize: {:?}",
            path,
            entity.err(),
        );
        let entity = entity.unwrap();

        // 基本完整性检查
        assert!(
            !entity.skill_id.is_empty(),
            "{:?} skill_id is empty",
            path
        );
        assert!(!entity.name.is_empty(), "{:?} name is empty", path);
        assert!(
            !entity.steps.is_empty(),
            "{:?} steps must not be empty",
            path
        );
        for (i, step) in entity.steps.iter().enumerate() {
            assert!(!step.action.is_empty(), "{:?} step[{i}] action empty", path);
            assert!(
                !step.validation.is_empty(),
                "{:?} step[{i}] validation empty",
                path
            );
        }
        assert!(
            !entity.index.trigger_keywords.is_empty(),
            "{:?} trigger_keywords must not be empty (otherwise user can't invoke)",
            path
        );

        found += 1;
    }

    assert!(found >= 5, "expected at least 5 demo skills, found {found}");
}

#[test]
fn demo_skills_have_unique_ids() {
    use std::collections::HashSet;
    let dir = demo_skills_dir();
    let mut ids = HashSet::new();
    for entry in std::fs::read_dir(&dir).expect("read demo skills dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let content = std::fs::read_to_string(&path).unwrap();
        let entity: agent_skill::SkillEntity = serde_json::from_str(&content).unwrap();
        assert!(
            ids.insert(entity.skill_id.clone()),
            "duplicate skill_id {} in {:?}",
            entity.skill_id,
            path
        );
    }
}

#[test]
fn demo_skill_actions_reference_known_capabilities() {
    // F7: demo skill 的 action 字段必须用 capability_vocab 已注册的 capability_id，
    // 否则免费版用户跑这些 skill 会被 422 InvalidCapabilityId 拒。
    use product_agentx::authz::capability_vocab::is_registered_agentx_capability;

    let dir = demo_skills_dir();
    for entry in std::fs::read_dir(&dir).expect("read demo skills dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let content = std::fs::read_to_string(&path).unwrap();
        let entity: agent_skill::SkillEntity = serde_json::from_str(&content).unwrap();
        for step in &entity.steps {
            assert!(
                is_registered_agentx_capability(&step.action),
                "{:?} step '{}' uses unregistered capability '{}'",
                path,
                step.step_id,
                step.action,
            );
        }
    }
}
