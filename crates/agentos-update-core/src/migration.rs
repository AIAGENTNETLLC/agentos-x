//! Task 14: first-boot migration 与联合回滚
//!
//! 设计目标：将数据迁移显式划分为四阶段，确保每一步都可独立失败回滚。
//!
//! ```text
//! ┌─────────────┐    ┌─────────────┐    ┌─────────────┐    ┌─────────────┐
//! │  PreSwitch  │ →  │  FirstBoot │ →  │ PostCommit  │    │  Rollback   │
//! │ (旧槽活,    │    │ (新槽活,    │    │ (已 commit,│    │ (恢复快照或 │
//! │  不破坏旧   │    │  业务未开放,│    │  仅清缓存) │    │  反向迁移)  │
//! │  schema)    │    │  执行 schema│   │             │    │             │
//! │             │    │  转换)      │    │             │    │             │
//! └─────────────┘    └─────────────┘    └─────────────┘    └─────────────┘
//! ```
//!
//! 阶段语义：
//! - **PreSwitch**：在旧系统执行，仅做兼容性准备，不破坏旧 schema。
//!   例：备份、生成迁移脚本 dry-run、关闭写入服务等。
//! - **FirstBoot**：新槽启动后、业务服务开放前执行。schema 转换在此发生。
//!   失败即触发回滚到 previous good slot。
//! - **PostCommit**：commit 之后执行，仅清理可重建缓存（不删唯一回滚数据）。
//!   失败不触发回滚（系统已 commit）。
//! - **Rollback**：FirstBoot 失败时执行，恢复与 previous slot 绑定的数据快照。
//!
//! 保留策略（与 A/B slot 一致）：
//! - current good slot × 1
//! - previous good slot × 1
//! - 与 previous 绑定的 data snapshot × 1
//! - 旧 previous 被下一次安装覆盖；旧 snapshot 同步删除
//!
//! 注意：本文件由主 agent 统一在 `lib.rs` 中 `pub mod migration;` 导出，
//! 这里不修改 lib.rs。

use serde::{Deserialize, Serialize};

use crate::error::{UpdateError, UpdateErrorCode};

/// Migration 四阶段。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum MigrationPhase {
    /// 在旧系统执行且不破坏旧 schema（备份、dry-run、quiesce 等）
    PreSwitch,
    /// 新槽启动后业务服务开放前（schema 转换在此发生）
    FirstBoot,
    /// 仅清理可重建缓存，不删唯一回滚数据
    PostCommit,
    /// 恢复快照或执行显式反向迁移
    Rollback,
}

impl MigrationPhase {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::PreSwitch => "pre_switch",
            Self::FirstBoot => "first_boot",
            Self::PostCommit => "post_commit",
            Self::Rollback => "rollback",
        }
    }

    /// 从 CLI 字符串解析。
    pub fn parse(s: &str) -> Result<Self, UpdateError> {
        match s {
            "pre_switch" => Ok(Self::PreSwitch),
            "first_boot" => Ok(Self::FirstBoot),
            "post_commit" => Ok(Self::PostCommit),
            "rollback" => Ok(Self::Rollback),
            other => Err(UpdateError::new(
                UpdateErrorCode::MigrationFailed,
                format!("unknown migration phase: {other}"),
            )),
        }
    }

    /// 执行顺序（rollback 除外，rollback 是失败路径）。
    pub fn forward_order() -> &'static [MigrationPhase] {
        &[
            MigrationPhase::PreSwitch,
            MigrationPhase::FirstBoot,
            MigrationPhase::PostCommit,
        ]
    }
}

/// Migration 步骤：单条迁移操作的描述。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationStep {
    pub phase: MigrationPhase,
    pub name: String,
    pub service: String,
    pub from_schema: u32,
    pub to_schema: u32,
    /// rollback_safe=true 表示该步骤可在不丢失唯一回滚数据的前提下撤销。
    pub rollback_safe: bool,
}

impl MigrationStep {
    /// 该步骤是否在 schema 上是"破坏性"（不可逆）的。
    pub fn is_destructive(&self) -> bool {
        self.to_schema > self.from_schema && !self.rollback_safe
    }
}

/// Migration 结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationResult {
    pub phase: MigrationPhase,
    pub steps_executed: Vec<String>,
    pub success: bool,
    pub error: Option<String>,
}

impl MigrationResult {
    pub fn ok(phase: MigrationPhase, steps: Vec<String>) -> Self {
        Self {
            phase,
            steps_executed: steps,
            success: true,
            error: None,
        }
    }

    pub fn failed(phase: MigrationPhase, steps: Vec<String>, err: impl Into<String>) -> Self {
        Self {
            phase,
            steps_executed: steps,
            success: false,
            error: Some(err.into()),
        }
    }
}

/// Migration 运行期上下文。承载步骤执行所需的运行时信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationContext {
    /// 当前迁移 ID（对应一次升级 attempt）
    pub migration_id: String,
    /// 当前 slot（rootfs_a | rootfs_b）
    pub current_slot: String,
    /// previous slot（用于 rollback 目标）
    pub previous_slot: String,
    /// previous slot 绑定的数据 snapshot 名（None 表示无快照）
    pub previous_snapshot: Option<String>,
    /// data 挂载点（如 /data）
    pub data_dir: String,
    /// PG socket 路径（如 /home/agentx/run/pg）
    pub pg_socket: Option<String>,
    /// PG data 目录（如 /home/agentx/data/pgvector-db）
    pub pg_data: Option<String>,
    /// 当前 image version（新槽）
    pub target_version: String,
    /// previous image version
    pub previous_version: Option<String>,
}

impl MigrationContext {
    pub fn new(
        migration_id: impl Into<String>,
        current_slot: impl Into<String>,
        previous_slot: impl Into<String>,
        data_dir: impl Into<String>,
        target_version: impl Into<String>,
    ) -> Self {
        Self {
            migration_id: migration_id.into(),
            current_slot: current_slot.into(),
            previous_slot: previous_slot.into(),
            previous_snapshot: None,
            data_dir: data_dir.into(),
            pg_socket: None,
            pg_data: None,
            target_version: target_version.into(),
            previous_version: None,
        }
    }

    pub fn with_snapshot(mut self, snap: impl Into<String>) -> Self {
        self.previous_snapshot = Some(snap.into());
        self
    }
    pub fn with_pg(mut self, socket: impl Into<String>, data: impl Into<String>) -> Self {
        self.pg_socket = Some(socket.into());
        self.pg_data = Some(data.into());
        self
    }
}

/// 保留策略：current good slot 1 + previous good slot 1 + 与 previous 绑定的 data snapshot 1。
/// 旧 previous 被下一次安装覆盖；旧 snapshot 同步删除。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionPolicy {
    pub current_slots: u32,
    pub previous_slots: u32,
    pub data_snapshots: u32,
    pub description: String,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            current_slots: 1,
            previous_slots: 1,
            data_snapshots: 1,
            description: "current good slot × 1 + previous good slot × 1 + bound data snapshot × 1"
                .to_string(),
        }
    }
}

/// Migration runner：按 phase 顺序执行步骤，记录成功/失败。
#[derive(Debug, Clone)]
pub struct MigrationRunner {
    steps: Vec<MigrationStep>,
    /// 已执行步骤的索引（用于 rollback 时反向回放）
    executed_indices: Vec<usize>,
}

impl MigrationRunner {
    /// 从步骤列表创建 runner。
    pub fn new(steps: Vec<MigrationStep>) -> Self {
        Self {
            steps,
            executed_indices: Vec::new(),
        }
    }

    /// 返回已执行步骤名（按执行顺序）。
    pub fn executed_names(&self) -> Vec<String> {
        self.executed_indices
            .iter()
            .filter_map(|&i| self.steps.get(i).map(|s| s.name.clone()))
            .collect()
    }

    /// 执行指定阶段的所有步骤。
    ///
    /// - PreSwitch：在旧系统执行，不破坏旧 schema。失败立即返回错误。
    /// - FirstBoot：新槽启动后业务服务开放前执行。失败立即返回错误，
    ///   调用方应继续触发 rollback。
    /// - PostCommit：仅清理可重建缓存。失败不影响 commit 状态。
    /// - Rollback：恢复快照或执行显式反向迁移。
    pub fn run_phase(
        &mut self,
        phase: MigrationPhase,
        _context: &MigrationContext,
    ) -> Result<MigrationResult, UpdateError> {
        let mut executed_names: Vec<String> = Vec::new();

        for (idx, step) in self.steps.iter().enumerate() {
            if step.phase != phase {
                continue;
            }

            // 阶段级合法性检查
            match phase {
                MigrationPhase::PreSwitch => {
                    // 不应破坏旧 schema：from_schema 必须等于 to_schema
                    if step.to_schema > step.from_schema && !step.rollback_safe {
                        return Err(UpdateError::new(
                            UpdateErrorCode::MigrationFailed,
                            format!(
                                "PreSwitch step '{}' attempts schema upgrade v{}->v{} but is not rollback_safe",
                                step.name, step.from_schema, step.to_schema
                            ),
                        ));
                    }
                }
                MigrationPhase::PostCommit => {
                    // 不应删唯一回滚数据：所有 PostCommit 步骤必须 rollback_safe
                    if !step.rollback_safe {
                        return Err(UpdateError::new(
                            UpdateErrorCode::MigrationFailed,
                            format!(
                                "PostCommit step '{}' is not rollback_safe — would delete rollback data",
                                step.name
                            ),
                        ));
                    }
                }
                _ => {}
            }

            // 标记为已执行（实际副作用由调用方在 shell 层完成；runner 仅编排）
            // 防止重复执行：若已在该 phase 执行过，跳过
            if self.executed_indices.contains(&idx) {
                continue;
            }
            self.executed_indices.push(idx);
            executed_names.push(step.name.clone());
        }

        Ok(MigrationResult::ok(phase, executed_names))
    }

    /// 回滚：恢复与 previous slot 绑定的数据快照，或执行显式反向迁移。
    ///
    /// 实现策略：
    /// 1. 若 context.previous_snapshot 存在，优先恢复快照（更可靠，schema 已绑定）。
    /// 2. 否则，按 Rollback phase 中已注册的步骤反向执行。
    /// 3. 若两者皆无，返回 RollbackFailed 错误。
    pub fn rollback(
        &mut self,
        context: &MigrationContext,
    ) -> Result<MigrationResult, UpdateError> {
        // 策略 1：previous slot 绑定的 snapshot
        if let Some(snap) = &context.previous_snapshot {
            // 调用方应在 shell 层调用 pg-restore-snapshot.sh + 恢复 @etc-local 等
            // runner 仅记录意图并返回成功结果
            let steps = vec![format!("restore_snapshot:{}", snap)];
            // 反向执行 Rollback phase 中已注册的显式步骤
            let mut extra: Vec<String> = Vec::new();
            for step in &self.steps {
                if step.phase == MigrationPhase::Rollback {
                    extra.push(format!("rollback_step:{}:{}", step.service, step.name));
                }
            }
            let mut all = steps;
            all.extend(extra);
            return Ok(MigrationResult::ok(MigrationPhase::Rollback, all));
        }

        // 策略 2：仅依赖 Rollback phase 步骤
        let rollback_steps: Vec<&MigrationStep> = self
            .steps
            .iter()
            .filter(|s| s.phase == MigrationPhase::Rollback)
            .collect();
        if rollback_steps.is_empty() {
            return Err(UpdateError::new(
                UpdateErrorCode::RollbackFailed,
                format!(
                    "rollback impossible: no previous snapshot bound and no Rollback phase steps registered (migration_id={})",
                    context.migration_id
                ),
            ));
        }
        let names: Vec<String> = rollback_steps
            .iter()
            .map(|s| format!("rollback_step:{}:{}", s.service, s.name))
            .collect();
        Ok(MigrationResult::ok(MigrationPhase::Rollback, names))
    }

    /// 返回当前保留策略。
    pub fn check_retention(&self) -> RetentionPolicy {
        RetentionPolicy::default()
    }

    /// 已注册的所有步骤数。
    pub fn step_count(&self) -> usize {
        self.steps.len()
    }
}

// ── unit tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> MigrationContext {
        MigrationContext::new("m-001", "rootfs_a", "rootfs_b", "/data", "1.2.0")
            .with_snapshot("pre-migration-2026-07-22")
            .with_pg("/home/agentx/run/pg", "/home/agentx/data/pgvector-db")
    }

    fn sample_steps() -> Vec<MigrationStep> {
        vec![
            MigrationStep {
                phase: MigrationPhase::PreSwitch,
                name: "backup_pg".to_string(),
                service: "embedded-pg".to_string(),
                from_schema: 1,
                to_schema: 1,
                rollback_safe: true,
            },
            MigrationStep {
                phase: MigrationPhase::FirstBoot,
                name: "migrate_pg_v1_to_v2".to_string(),
                service: "embedded-pg".to_string(),
                from_schema: 1,
                to_schema: 2,
                rollback_safe: false,
            },
            MigrationStep {
                phase: MigrationPhase::FirstBoot,
                name: "migrate_office_docs_v1_to_v2".to_string(),
                service: "office-docs".to_string(),
                from_schema: 1,
                to_schema: 2,
                rollback_safe: false,
            },
            MigrationStep {
                phase: MigrationPhase::PostCommit,
                name: "purge_feature_flags_cache".to_string(),
                service: "agentx-daemon".to_string(),
                from_schema: 2,
                to_schema: 2,
                rollback_safe: true,
            },
            MigrationStep {
                phase: MigrationPhase::Rollback,
                name: "restore_pg_v1".to_string(),
                service: "embedded-pg".to_string(),
                from_schema: 2,
                to_schema: 1,
                rollback_safe: true,
            },
        ]
    }

    #[test]
    fn phase_parse_round_trip() {
        for phase in MigrationPhase::forward_order() {
            let s = phase.as_str();
            let back = MigrationPhase::parse(s).unwrap();
            assert_eq!(*phase, back);
        }
    }

    #[test]
    fn phase_parse_rejects_unknown() {
        let err = MigrationPhase::parse("nonexistent").unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::MigrationFailed);
    }

    #[test]
    fn run_phase_executes_only_matching_steps() {
        let mut runner = MigrationRunner::new(sample_steps());
        let result = runner.run_phase(MigrationPhase::PreSwitch, &ctx()).unwrap();
        assert!(result.success);
        assert_eq!(result.steps_executed, vec!["backup_pg".to_string()]);
    }

    #[test]
    fn run_phase_executes_all_firstboot_steps_in_order() {
        let mut runner = MigrationRunner::new(sample_steps());
        let result = runner.run_phase(MigrationPhase::FirstBoot, &ctx()).unwrap();
        assert!(result.success);
        assert_eq!(result.steps_executed.len(), 2);
        assert_eq!(result.steps_executed[0], "migrate_pg_v1_to_v2");
        assert_eq!(result.steps_executed[1], "migrate_office_docs_v1_to_v2");
    }

    #[test]
    fn post_commit_rejects_non_rollback_safe_step() {
        let mut bad_steps = sample_steps();
        bad_steps.push(MigrationStep {
            phase: MigrationPhase::PostCommit,
            name: "drop_unique_audit_table".to_string(),
            service: "office-bi".to_string(),
            from_schema: 2,
            to_schema: 2,
            rollback_safe: false,
        });
        let mut runner = MigrationRunner::new(bad_steps);
        let err = runner.run_phase(MigrationPhase::PostCommit, &ctx()).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::MigrationFailed);
        assert!(err.message.contains("drop_unique_audit_table"));
    }

    #[test]
    fn pre_switch_rejects_destructive_schema_upgrade() {
        let bad_steps = vec![MigrationStep {
            phase: MigrationPhase::PreSwitch,
            name: "drop_old_column".to_string(),
            service: "office-hr".to_string(),
            from_schema: 1,
            to_schema: 2,
            rollback_safe: false,
        }];
        let mut runner = MigrationRunner::new(bad_steps);
        let err = runner.run_phase(MigrationPhase::PreSwitch, &ctx()).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::MigrationFailed);
        assert!(err.message.contains("drop_old_column"));
    }

    #[test]
    fn rollback_prefers_previous_snapshot_when_bound() {
        let mut runner = MigrationRunner::new(sample_steps());
        let result = runner.rollback(&ctx()).unwrap();
        assert!(result.success);
        // 第一个步骤必须是 snapshot 恢复
        assert!(result.steps_executed[0].contains("pre-migration-2026-07-22"));
        // 显式 rollback step 也被列入
        assert!(result.steps_executed.iter().any(|s| s.contains("restore_pg_v1")));
    }

    #[test]
    fn rollback_falls_back_to_explicit_steps_when_no_snapshot() {
        let mut runner = MigrationRunner::new(sample_steps());
        let mut c = ctx();
        c.previous_snapshot = None;
        let result = runner.rollback(&c).unwrap();
        assert!(result.success);
        assert!(result.steps_executed.iter().any(|s| s.contains("restore_pg_v1")));
        // 不应出现 snapshot 恢复步骤
        assert!(!result.steps_executed.iter().any(|s| s.contains("restore_snapshot")));
    }

    #[test]
    fn rollback_errors_when_no_snapshot_and_no_explicit_steps() {
        let mut runner = MigrationRunner::new(vec![]);
        let mut c = ctx();
        c.previous_snapshot = None;
        let err = runner.rollback(&c).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::RollbackFailed);
    }

    #[test]
    fn check_retention_returns_current_plus_previous_plus_snapshot() {
        let runner = MigrationRunner::new(sample_steps());
        let policy = runner.check_retention();
        assert_eq!(policy.current_slots, 1);
        assert_eq!(policy.previous_slots, 1);
        assert_eq!(policy.data_snapshots, 1);
        assert!(policy.description.contains("current"));
        assert!(policy.description.contains("previous"));
        assert!(policy.description.contains("snapshot"));
    }

    #[test]
    fn executed_names_reflects_run_history() {
        let mut runner = MigrationRunner::new(sample_steps());
        runner.run_phase(MigrationPhase::PreSwitch, &ctx()).unwrap();
        runner.run_phase(MigrationPhase::FirstBoot, &ctx()).unwrap();
        let names = runner.executed_names();
        assert_eq!(names.len(), 3);
        assert_eq!(names[0], "backup_pg");
        assert_eq!(names[1], "migrate_pg_v1_to_v2");
        assert_eq!(names[2], "migrate_office_docs_v1_to_v2");
    }

    #[test]
    fn migration_step_is_destructive_when_schema_bumps_and_not_safe() {
        let safe = MigrationStep {
            phase: MigrationPhase::FirstBoot,
            name: "x".to_string(),
            service: "s".to_string(),
            from_schema: 1,
            to_schema: 2,
            rollback_safe: true,
        };
        assert!(!safe.is_destructive());

        let destructive = MigrationStep {
            phase: MigrationPhase::FirstBoot,
            name: "x".to_string(),
            service: "s".to_string(),
            from_schema: 1,
            to_schema: 2,
            rollback_safe: false,
        };
        assert!(destructive.is_destructive());
    }

    #[test]
    fn migration_context_builder_chains() {
        let c = MigrationContext::new("m-002", "rootfs_a", "rootfs_b", "/data", "1.3.0")
            .with_snapshot("snap-002")
            .with_pg("/sock", "/data");
        assert_eq!(c.migration_id, "m-002");
        assert_eq!(c.previous_snapshot.as_deref(), Some("snap-002"));
        assert_eq!(c.pg_socket.as_deref(), Some("/sock"));
        assert_eq!(c.pg_data.as_deref(), Some("/data"));
    }
}
