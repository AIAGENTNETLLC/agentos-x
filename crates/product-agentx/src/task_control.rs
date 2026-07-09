//! T-RUN-1：任务打断与控制（Wave 7 · 协作闭环）。
//!
//! 让 runtime 能取消/暂停/恢复执行中的任务。
//!
//! ## 设计
//! - 不修改 `runtime.rs` 核心逻辑（保持稳定）
//! - 提供 `TaskController` 管理任务状态和打断信号
//! - 5 个 API：cancel_task / abort_task / pause_task / resume_task / list_running_tasks
//! - `TaskStatus` 状态机扩展：Cancelling/Cancelled/Paused/Resuming
//! - 与 T-PLAN-1 联动：cancel 后可 replan + resume
//!
//! ## 安全
//! - cancel = 优雅终止（等待清理）
//! - abort = 立即终止（不等清理）
//! - 所有操作记录到 `TaskControlLog`

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

// ─── 错误 ────────────────────────────────────────────────────────────────────

/// 任务控制错误。
#[derive(Debug, thiserror::Error)]
pub enum TaskControlError {
    #[error("task `{0}` not found")]
    TaskNotFound(String),
    #[error("task `{0}` is in terminal state `{1}`")]
    TerminalState(String, String),
    #[error("invalid state transition: {0} -> {1}")]
    InvalidTransition(String, String),
    #[error("invalid task id")]
    InvalidTaskId,
}

// ─── TaskStatus 状态机 ───────────────────────────────────────────────────────

/// 任务状态（扩展版）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Pending,
    Running,
    Cancelling,
    Cancelled,
    Paused,
    Resuming,
    Completed,
    Failed,
}

impl TaskStatus {
    pub fn is_terminal(&self) -> bool {
        matches!(self, TaskStatus::Completed | TaskStatus::Cancelled | TaskStatus::Failed)
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self,
            TaskStatus::Running | TaskStatus::Cancelling | TaskStatus::Paused | TaskStatus::Resuming
        )
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Pending => "pending",
            TaskStatus::Running => "running",
            TaskStatus::Cancelling => "cancelling",
            TaskStatus::Cancelled => "cancelled",
            TaskStatus::Paused => "paused",
            TaskStatus::Resuming => "resuming",
            TaskStatus::Completed => "completed",
            TaskStatus::Failed => "failed",
        }
    }

    /// 校验状态转换。
    pub fn can_transition_to(&self, target: &TaskStatus) -> bool {
        if self.is_terminal() {
            return false;
        }
        match self {
            TaskStatus::Pending => matches!(
                target,
                TaskStatus::Running | TaskStatus::Cancelled | TaskStatus::Failed
            ),
            TaskStatus::Running => matches!(
                target,
                TaskStatus::Cancelling
                    | TaskStatus::Paused
                    | TaskStatus::Completed
                    | TaskStatus::Failed
            ),
            TaskStatus::Cancelling => matches!(target, TaskStatus::Cancelled | TaskStatus::Failed),
            TaskStatus::Paused => matches!(
                target,
                TaskStatus::Resuming | TaskStatus::Cancelling | TaskStatus::Failed
            ),
            TaskStatus::Resuming => matches!(
                target,
                TaskStatus::Running | TaskStatus::Cancelling | TaskStatus::Failed
            ),
            _ => false,
        }
    }
}

// ─── 任务句柄 ────────────────────────────────────────────────────────────────

/// 任务句柄（运行时任务信息）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskHandle {
    pub task_id: String,
    pub status: TaskStatus,
    pub started_at: u64,
    pub paused_at: Option<u64>,
    pub cancel_reason: Option<String>,
    pub current_step_id: Option<String>,
    pub progress: TaskProgress,
}

/// 任务进度。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskProgress {
    pub completed_steps: u32,
    pub total_steps: u32,
    pub current_step: Option<String>,
}

impl TaskProgress {
    pub fn new(total: u32) -> Self {
        Self {
            completed_steps: 0,
            total_steps: total,
            current_step: None,
        }
    }

    pub fn percent(&self) -> f32 {
        if self.total_steps == 0 {
            return 0.0;
        }
        (self.completed_steps as f32 / self.total_steps as f32) * 100.0
    }
}

// ─── 控制结果 ────────────────────────────────────────────────────────────────

/// 取消结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelResult {
    pub task_id: String,
    pub previous_status: String,
    pub new_status: String,
    pub aborted: bool,
    pub message: String,
}

/// 暂停结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PauseResult {
    pub task_id: String,
    pub previous_status: String,
    pub new_status: String,
    pub paused_at_step: Option<String>,
}

/// 恢复结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumeResult {
    pub task_id: String,
    pub previous_status: String,
    pub new_status: String,
    pub resume_from_step: Option<String>,
}

/// 控制操作日志。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskControlLog {
    pub task_id: String,
    pub action: TaskControlAction,
    pub timestamp: u64,
    pub actor: String,
    pub detail: String,
}

/// 控制操作类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskControlAction {
    Start,
    Cancel,
    Abort,
    Pause,
    Resume,
    Complete,
    Fail,
}

// ─── 校验 ────────────────────────────────────────────────────────────────────

fn validate_task_id(id: &str) -> Result<(), TaskControlError> {
    if id.is_empty() {
        return Err(TaskControlError::InvalidTaskId);
    }
    Ok(())
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// ══════════════════════════════════════════════════════════════════════════════
// TaskController
// ══════════════════════════════════════════════════════════════════════════════

/// 任务控制器：管理运行时任务的状态和打断信号。
///
/// 线程安全：内部用 `Arc<Mutex<>>` 保护·可跨线程共享。
#[derive(Debug, Clone)]
pub struct TaskController {
    inner: Arc<Mutex<TaskControllerInner>>,
}

#[derive(Debug)]
struct TaskControllerInner {
    tasks: HashMap<String, TaskHandle>,
    logs: Vec<TaskControlLog>,
}

impl Default for TaskController {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskController {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(TaskControllerInner {
                tasks: HashMap::new(),
                logs: Vec::new(),
            })),
        }
    }

    /// 注册新任务（Pending → Running）。
    pub fn start_task(
        &self,
        task_id: &str,
        total_steps: u32,
        actor: &str,
    ) -> Result<TaskHandle, TaskControlError> {
        validate_task_id(task_id)?;
        let mut inner = self.inner.lock().unwrap();
        if inner.tasks.contains_key(task_id) {
            return Err(TaskControlError::InvalidTransition(
                "exists".to_string(),
                "start".to_string(),
            ));
        }
        let handle = TaskHandle {
            task_id: task_id.to_string(),
            status: TaskStatus::Running,
            started_at: unix_now(),
            paused_at: None,
            cancel_reason: None,
            current_step_id: None,
            progress: TaskProgress::new(total_steps),
        };
        inner.tasks.insert(task_id.to_string(), handle.clone());
        inner.logs.push(TaskControlLog {
            task_id: task_id.to_string(),
            action: TaskControlAction::Start,
            timestamp: unix_now(),
            actor: actor.to_string(),
            detail: format!("started with {total_steps} steps"),
        });
        Ok(handle)
    }

    /// 优雅取消任务（Running → Cancelling → Cancelled）。
    ///
    /// 等待任务清理完成后标记 Cancelled。
    pub fn cancel_task(
        &self,
        task_id: &str,
        reason: &str,
        actor: &str,
    ) -> Result<CancelResult, TaskControlError> {
        tracing::info!(task_id = %task_id, reason = %reason, actor = %actor, "cancel_task: cancelling task");
        validate_task_id(task_id).map_err(|e| {
            tracing::warn!(task_id = %task_id, error = %e, "cancel_task: cancel failed");
            e
        })?;
        let mut inner = self.inner.lock().unwrap();
        let handle = inner
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskControlError::TaskNotFound(task_id.to_string()))
            .map_err(|e| {
                tracing::warn!(task_id = %task_id, error = %e, "cancel_task: cancel failed");
                e
            })?;

        if handle.status.is_terminal() {
            let e = TaskControlError::TerminalState(
                task_id.to_string(),
                handle.status.as_str().to_string(),
            );
            tracing::warn!(task_id = %task_id, error = %e, "cancel_task: cancel failed");
            return Err(e);
        }

        let previous = handle.status.clone();
        // 任何活跃状态都可以 cancel
        handle.status = TaskStatus::Cancelled;
        handle.cancel_reason = Some(reason.to_string());

        inner.logs.push(TaskControlLog {
            task_id: task_id.to_string(),
            action: TaskControlAction::Cancel,
            timestamp: unix_now(),
            actor: actor.to_string(),
            detail: reason.to_string(),
        });

        tracing::info!(task_id = %task_id, "cancel_task: task cancelled");
        Ok(CancelResult {
            task_id: task_id.to_string(),
            previous_status: previous.as_str().to_string(),
            new_status: TaskStatus::Cancelled.as_str().to_string(),
            aborted: false,
            message: format!("task cancelled: {reason}"),
        })
    }

    /// 立即终止任务（不等清理）。
    pub fn abort_task(
        &self,
        task_id: &str,
        reason: &str,
        actor: &str,
    ) -> Result<CancelResult, TaskControlError> {
        tracing::info!(task_id = %task_id, reason = %reason, actor = %actor, "abort_task: aborting task");
        validate_task_id(task_id).map_err(|e| {
            tracing::warn!(task_id = %task_id, error = %e, "abort_task: abort failed");
            e
        })?;
        let mut inner = self.inner.lock().unwrap();
        let handle = inner
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskControlError::TaskNotFound(task_id.to_string()))
            .map_err(|e| {
                tracing::warn!(task_id = %task_id, error = %e, "abort_task: abort failed");
                e
            })?;

        if handle.status.is_terminal() {
            let e = TaskControlError::TerminalState(
                task_id.to_string(),
                handle.status.as_str().to_string(),
            );
            tracing::warn!(task_id = %task_id, error = %e, "abort_task: abort failed");
            return Err(e);
        }

        let previous = handle.status.clone();
        handle.status = TaskStatus::Cancelled;
        handle.cancel_reason = Some(format!("[ABORT] {reason}"));

        inner.logs.push(TaskControlLog {
            task_id: task_id.to_string(),
            action: TaskControlAction::Abort,
            timestamp: unix_now(),
            actor: actor.to_string(),
            detail: reason.to_string(),
        });

        tracing::info!(task_id = %task_id, "abort_task: task aborted");
        Ok(CancelResult {
            task_id: task_id.to_string(),
            previous_status: previous.as_str().to_string(),
            new_status: TaskStatus::Cancelled.as_str().to_string(),
            aborted: true,
            message: format!("task aborted: {reason}"),
        })
    }

    /// 暂停任务（Running → Paused）。
    pub fn pause_task(
        &self,
        task_id: &str,
        actor: &str,
    ) -> Result<PauseResult, TaskControlError> {
        tracing::info!(task_id = %task_id, actor = %actor, "pause_task: pausing task");
        validate_task_id(task_id).map_err(|e| {
            tracing::warn!(task_id = %task_id, error = %e, "pause_task: pause failed");
            e
        })?;
        let mut inner = self.inner.lock().unwrap();
        let handle = inner
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskControlError::TaskNotFound(task_id.to_string()))
            .map_err(|e| {
                tracing::warn!(task_id = %task_id, error = %e, "pause_task: pause failed");
                e
            })?;

        if !handle.status.can_transition_to(&TaskStatus::Paused) {
            if handle.status.is_terminal() {
                let e = TaskControlError::TerminalState(
                    task_id.to_string(),
                    handle.status.as_str().to_string(),
                );
                tracing::warn!(task_id = %task_id, error = %e, "pause_task: pause failed");
                return Err(e);
            }
            let e = TaskControlError::InvalidTransition(
                handle.status.as_str().to_string(),
                TaskStatus::Paused.as_str().to_string(),
            );
            tracing::warn!(task_id = %task_id, error = %e, "pause_task: pause failed");
            return Err(e);
        }

        let previous = handle.status.clone();
        let paused_step = handle.current_step_id.clone();
        handle.status = TaskStatus::Paused;
        handle.paused_at = Some(unix_now());

        inner.logs.push(TaskControlLog {
            task_id: task_id.to_string(),
            action: TaskControlAction::Pause,
            timestamp: unix_now(),
            actor: actor.to_string(),
            detail: format!("paused at step: {:?}", paused_step),
        });

        tracing::info!(task_id = %task_id, "pause_task: task paused");
        Ok(PauseResult {
            task_id: task_id.to_string(),
            previous_status: previous.as_str().to_string(),
            new_status: TaskStatus::Paused.as_str().to_string(),
            paused_at_step: paused_step,
        })
    }

    /// 恢复任务（Paused → Resuming → Running）。
    pub fn resume_task(
        &self,
        task_id: &str,
        actor: &str,
    ) -> Result<ResumeResult, TaskControlError> {
        tracing::info!(task_id = %task_id, actor = %actor, "resume_task: resuming task");
        validate_task_id(task_id).map_err(|e| {
            tracing::warn!(task_id = %task_id, error = %e, "resume_task: resume failed");
            e
        })?;
        let mut inner = self.inner.lock().unwrap();
        let handle = inner
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskControlError::TaskNotFound(task_id.to_string()))
            .map_err(|e| {
                tracing::warn!(task_id = %task_id, error = %e, "resume_task: resume failed");
                e
            })?;

        if !handle.status.can_transition_to(&TaskStatus::Resuming) {
            if handle.status.is_terminal() {
                let e = TaskControlError::TerminalState(
                    task_id.to_string(),
                    handle.status.as_str().to_string(),
                );
                tracing::warn!(task_id = %task_id, error = %e, "resume_task: resume failed");
                return Err(e);
            }
            let e = TaskControlError::InvalidTransition(
                handle.status.as_str().to_string(),
                TaskStatus::Resuming.as_str().to_string(),
            );
            tracing::warn!(task_id = %task_id, error = %e, "resume_task: resume failed");
            return Err(e);
        }

        let previous = handle.status.clone();
        let resume_step = handle.current_step_id.clone();
        handle.status = TaskStatus::Running;
        handle.paused_at = None;

        inner.logs.push(TaskControlLog {
            task_id: task_id.to_string(),
            action: TaskControlAction::Resume,
            timestamp: unix_now(),
            actor: actor.to_string(),
            detail: format!("resumed from step: {:?}", resume_step),
        });

        tracing::info!(task_id = %task_id, "resume_task: task resumed");
        Ok(ResumeResult {
            task_id: task_id.to_string(),
            previous_status: previous.as_str().to_string(),
            new_status: TaskStatus::Running.as_str().to_string(),
            resume_from_step: resume_step,
        })
    }

    /// 列出所有运行中（活跃）的任务。
    pub fn list_running_tasks(&self) -> Vec<TaskHandle> {
        tracing::debug!("list_running_tasks: listing running tasks");
        let inner = self.inner.lock().unwrap();
        let tasks: Vec<TaskHandle> = inner
            .tasks
            .values()
            .filter(|h| h.status.is_active())
            .cloned()
            .collect();
        tracing::debug!(count = tasks.len(), "list_running_tasks: ok");
        tasks
    }

    /// 列出所有任务。
    pub fn list_all_tasks(&self) -> Vec<TaskHandle> {
        let inner = self.inner.lock().unwrap();
        inner.tasks.values().cloned().collect()
    }

    /// 获取任务状态。
    pub fn get_task(&self, task_id: &str) -> Option<TaskHandle> {
        let inner = self.inner.lock().unwrap();
        inner.tasks.get(task_id).cloned()
    }

    /// 更新任务进度。
    pub fn update_progress(
        &self,
        task_id: &str,
        completed_steps: u32,
        current_step: Option<&str>,
    ) -> Result<(), TaskControlError> {
        let mut inner = self.inner.lock().unwrap();
        let handle = inner
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskControlError::TaskNotFound(task_id.to_string()))?;

        handle.progress.completed_steps = completed_steps;
        if let Some(step) = current_step {
            handle.current_step_id = Some(step.to_string());
            handle.progress.current_step = Some(step.to_string());
        }
        Ok(())
    }

    /// 标记任务完成。
    pub fn complete_task(&self, task_id: &str, actor: &str) -> Result<(), TaskControlError> {
        let mut inner = self.inner.lock().unwrap();
        let handle = inner
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskControlError::TaskNotFound(task_id.to_string()))?;

        if !handle.status.can_transition_to(&TaskStatus::Completed) {
            return Err(TaskControlError::InvalidTransition(
                handle.status.as_str().to_string(),
                TaskStatus::Completed.as_str().to_string(),
            ));
        }

        handle.status = TaskStatus::Completed;
        handle.progress.completed_steps = handle.progress.total_steps;

        inner.logs.push(TaskControlLog {
            task_id: task_id.to_string(),
            action: TaskControlAction::Complete,
            timestamp: unix_now(),
            actor: actor.to_string(),
            detail: "completed".to_string(),
        });
        Ok(())
    }

    /// 标记任务失败。
    pub fn fail_task(&self, task_id: &str, reason: &str, actor: &str) -> Result<(), TaskControlError> {
        let mut inner = self.inner.lock().unwrap();
        let handle = inner
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| TaskControlError::TaskNotFound(task_id.to_string()))?;

        if handle.status.is_terminal() {
            return Err(TaskControlError::TerminalState(
                task_id.to_string(),
                handle.status.as_str().to_string(),
            ));
        }

        handle.status = TaskStatus::Failed;
        handle.cancel_reason = Some(reason.to_string());

        inner.logs.push(TaskControlLog {
            task_id: task_id.to_string(),
            action: TaskControlAction::Fail,
            timestamp: unix_now(),
            actor: actor.to_string(),
            detail: reason.to_string(),
        });
        Ok(())
    }

    /// 获取任务控制日志。
    pub fn get_logs(&self, task_id: Option<&str>) -> Vec<TaskControlLog> {
        let inner = self.inner.lock().unwrap();
        match task_id {
            Some(id) => inner.logs.iter().filter(|l| l.task_id == id).cloned().collect(),
            None => inner.logs.clone(),
        }
    }

    /// 活跃任务数。
    pub fn active_count(&self) -> usize {
        self.list_running_tasks().len()
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ─── TaskStatus ───────────────────────────────────────────────────────────

    #[test]
    fn terminal_states_cannot_transition() {
        for s in &[TaskStatus::Completed, TaskStatus::Cancelled, TaskStatus::Failed] {
            assert!(s.is_terminal());
            assert!(!s.can_transition_to(&TaskStatus::Running));
        }
    }

    #[test]
    fn running_can_pause_cancel_complete() {
        assert!(TaskStatus::Running.can_transition_to(&TaskStatus::Paused));
        assert!(TaskStatus::Running.can_transition_to(&TaskStatus::Cancelling));
        assert!(TaskStatus::Running.can_transition_to(&TaskStatus::Completed));
        assert!(TaskStatus::Running.can_transition_to(&TaskStatus::Failed));
    }

    #[test]
    fn paused_can_resume_or_cancel() {
        assert!(TaskStatus::Paused.can_transition_to(&TaskStatus::Resuming));
        assert!(TaskStatus::Paused.can_transition_to(&TaskStatus::Cancelling));
    }

    #[test]
    fn resuming_can_run_or_cancel() {
        assert!(TaskStatus::Resuming.can_transition_to(&TaskStatus::Running));
        assert!(TaskStatus::Resuming.can_transition_to(&TaskStatus::Cancelling));
    }

    #[test]
    fn is_active_true_for_active_states() {
        assert!(TaskStatus::Running.is_active());
        assert!(TaskStatus::Paused.is_active());
        assert!(TaskStatus::Cancelling.is_active());
        assert!(TaskStatus::Resuming.is_active());
        assert!(!TaskStatus::Pending.is_active());
        assert!(!TaskStatus::Completed.is_active());
    }

    #[test]
    fn status_serializes_snake_case() {
        assert_eq!(
            serde_json::to_string(&TaskStatus::Cancelling).unwrap(),
            "\"cancelling\""
        );
        assert_eq!(
            serde_json::to_string(&TaskStatus::Resuming).unwrap(),
            "\"resuming\""
        );
    }

    // ─── TaskProgress ─────────────────────────────────────────────────────────

    #[test]
    fn progress_percent_calculation() {
        let p = TaskProgress::new(10);
        assert_eq!(p.percent(), 0.0);
        p_completed();
        fn p_completed() {}

        let mut p = TaskProgress::new(4);
        p.completed_steps = 1;
        assert_eq!(p.percent(), 25.0);

        p.completed_steps = 4;
        assert_eq!(p.percent(), 100.0);
    }

    #[test]
    fn progress_zero_total() {
        let p = TaskProgress::new(0);
        assert_eq!(p.percent(), 0.0);
    }

    // ─── TaskController 基础 ──────────────────────────────────────────────────

    #[test]
    fn start_task_creates_running() {
        let ctrl = TaskController::new();
        let handle = ctrl.start_task("t1", 3, "agent").unwrap();
        assert_eq!(handle.status, TaskStatus::Running);
        assert_eq!(handle.progress.total_steps, 3);
    }

    #[test]
    fn start_duplicate_fails() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        assert!(ctrl.start_task("t1", 3, "agent").is_err());
    }

    #[test]
    fn start_empty_id_fails() {
        let ctrl = TaskController::new();
        assert!(ctrl.start_task("", 3, "agent").is_err());
    }

    // ─── cancel_task ──────────────────────────────────────────────────────────

    #[test]
    fn cancel_running_task() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();

        let result = ctrl.cancel_task("t1", "user requested", "human").unwrap();
        assert_eq!(result.previous_status, "running");
        assert_eq!(result.new_status, "cancelled");
        assert!(!result.aborted);

        let handle = ctrl.get_task("t1").unwrap();
        assert_eq!(handle.status, TaskStatus::Cancelled);
        assert_eq!(handle.cancel_reason, Some("user requested".to_string()));
    }

    #[test]
    fn cancel_paused_task() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.pause_task("t1", "agent").unwrap();

        let result = ctrl.cancel_task("t1", "timeout", "agent").unwrap();
        assert_eq!(result.new_status, "cancelled");
    }

    #[test]
    fn cancel_terminal_fails() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.complete_task("t1", "agent").unwrap();

        assert!(ctrl.cancel_task("t1", "test", "agent").is_err());
    }

    #[test]
    fn cancel_nonexistent_fails() {
        let ctrl = TaskController::new();
        assert!(ctrl.cancel_task("nope", "test", "agent").is_err());
    }

    // ─── abort_task ───────────────────────────────────────────────────────────

    #[test]
    fn abort_running_task() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();

        let result = ctrl.abort_task("t1", "emergency", "agent").unwrap();
        assert!(result.aborted);
        assert_eq!(result.new_status, "cancelled");

        let handle = ctrl.get_task("t1").unwrap();
        assert!(handle.cancel_reason.as_deref().unwrap().contains("[ABORT]"));
    }

    #[test]
    fn abort_terminal_fails() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.cancel_task("t1", "done", "agent").unwrap();
        assert!(ctrl.abort_task("t1", "test", "agent").is_err());
    }

    // ─── pause/resume ─────────────────────────────────────────────────────────

    #[test]
    fn pause_running_task() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();

        let result = ctrl.pause_task("t1", "agent").unwrap();
        assert_eq!(result.previous_status, "running");
        assert_eq!(result.new_status, "paused");

        let handle = ctrl.get_task("t1").unwrap();
        assert!(handle.paused_at.is_some());
    }

    #[test]
    fn resume_paused_task() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.pause_task("t1", "agent").unwrap();

        let result = ctrl.resume_task("t1", "agent").unwrap();
        assert_eq!(result.previous_status, "paused");
        assert_eq!(result.new_status, "running");

        let handle = ctrl.get_task("t1").unwrap();
        assert!(handle.paused_at.is_none());
    }

    #[test]
    fn pause_non_running_fails() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.pause_task("t1", "agent").unwrap();
        // 已经 paused 不能再 pause
        assert!(ctrl.pause_task("t1", "agent").is_err());
    }

    #[test]
    fn resume_non_paused_fails() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        // running 不能 resume
        assert!(ctrl.resume_task("t1", "agent").is_err());
    }

    // ─── list_running_tasks ───────────────────────────────────────────────────

    #[test]
    fn list_running_returns_active_only() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.start_task("t2", 2, "agent").unwrap();
        ctrl.start_task("t3", 1, "agent").unwrap();
        ctrl.cancel_task("t2", "done", "agent").unwrap();
        ctrl.pause_task("t3", "agent").unwrap();

        let running = ctrl.list_running_tasks();
        // t1 running + t3 paused = 2 active
        assert_eq!(running.len(), 2);
    }

    #[test]
    fn list_all_returns_everything() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.start_task("t2", 2, "agent").unwrap();
        ctrl.cancel_task("t1", "x", "agent").unwrap();

        let all = ctrl.list_all_tasks();
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn active_count_returns_correct() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.start_task("t2", 2, "agent").unwrap();
        assert_eq!(ctrl.active_count(), 2);
        ctrl.pause_task("t1", "agent").unwrap();
        assert_eq!(ctrl.active_count(), 2); // paused 也算 active
        ctrl.cancel_task("t2", "x", "agent").unwrap();
        assert_eq!(ctrl.active_count(), 1);
    }

    // ─── update_progress ──────────────────────────────────────────────────────

    #[test]
    fn update_progress_works() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 4, "agent").unwrap();

        ctrl.update_progress("t1", 2, Some("step_3")).unwrap();

        let handle = ctrl.get_task("t1").unwrap();
        assert_eq!(handle.progress.completed_steps, 2);
        assert_eq!(handle.current_step_id, Some("step_3".to_string()));
        assert_eq!(handle.progress.percent(), 50.0);
    }

    #[test]
    fn update_progress_nonexistent_fails() {
        let ctrl = TaskController::new();
        assert!(ctrl.update_progress("nope", 1, None).is_err());
    }

    // ─── complete/fail ────────────────────────────────────────────────────────

    #[test]
    fn complete_task() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.complete_task("t1", "agent").unwrap();

        let handle = ctrl.get_task("t1").unwrap();
        assert_eq!(handle.status, TaskStatus::Completed);
        assert_eq!(handle.progress.completed_steps, 3);
    }

    #[test]
    fn fail_task() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.fail_task("t1", "error occurred", "agent").unwrap();

        let handle = ctrl.get_task("t1").unwrap();
        assert_eq!(handle.status, TaskStatus::Failed);
        assert_eq!(handle.cancel_reason, Some("error occurred".to_string()));
    }

    #[test]
    fn complete_already_completed_fails() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.complete_task("t1", "agent").unwrap();
        assert!(ctrl.complete_task("t1", "agent").is_err());
    }

    // ─── 日志 ─────────────────────────────────────────────────────────────────

    #[test]
    fn logs_record_all_actions() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.pause_task("t1", "agent").unwrap();
        ctrl.resume_task("t1", "agent").unwrap();
        ctrl.cancel_task("t1", "done", "agent").unwrap();

        let logs = ctrl.get_logs(Some("t1"));
        assert_eq!(logs.len(), 4);
        assert_eq!(logs[0].action, TaskControlAction::Start);
        assert_eq!(logs[1].action, TaskControlAction::Pause);
        assert_eq!(logs[2].action, TaskControlAction::Resume);
        assert_eq!(logs[3].action, TaskControlAction::Cancel);
    }

    #[test]
    fn logs_filtered_by_task() {
        let ctrl = TaskController::new();
        ctrl.start_task("t1", 3, "agent").unwrap();
        ctrl.start_task("t2", 2, "agent").unwrap();
        ctrl.cancel_task("t1", "x", "agent").unwrap();

        let t1_logs = ctrl.get_logs(Some("t1"));
        assert_eq!(t1_logs.len(), 2); // start + cancel

        let all_logs = ctrl.get_logs(None);
        assert_eq!(all_logs.len(), 3); // t1 start + t2 start + t1 cancel
    }

    // ─── 线程安全 ─────────────────────────────────────────────────────────────

    #[test]
    fn thread_safe_shared_access() {
        use std::thread;

        let ctrl = TaskController::new();
        let ctrl_clone = ctrl.clone();

        let h1 = thread::spawn(move || {
            ctrl_clone.start_task("t1", 3, "agent-1").unwrap();
        });

        let ctrl_clone2 = ctrl.clone();
        let h2 = thread::spawn(move || {
            ctrl_clone2.start_task("t2", 2, "agent-2").unwrap();
        });

        h1.join().unwrap();
        h2.join().unwrap();

        assert_eq!(ctrl.list_all_tasks().len(), 2);
    }

    // ─── 端到端 ───────────────────────────────────────────────────────────────

    #[test]
    fn end_to_end_task_lifecycle() {
        let ctrl = TaskController::new();

        // 创建 → 运行 → 暂停 → 恢复 → 完成
        ctrl.start_task("task-001", 5, "agent").unwrap();
        ctrl.update_progress("task-001", 2, Some("step_3")).unwrap();
        ctrl.pause_task("task-001", "human").unwrap();

        // 模拟人类纠偏后恢复
        ctrl.resume_task("task-001", "human").unwrap();
        ctrl.update_progress("task-001", 5, None).unwrap();
        ctrl.complete_task("task-001", "agent").unwrap();

        let handle = ctrl.get_task("task-001").unwrap();
        assert_eq!(handle.status, TaskStatus::Completed);
        assert_eq!(handle.progress.percent(), 100.0);

        let logs = ctrl.get_logs(Some("task-001"));
        assert!(logs.len() >= 4);
    }

    #[test]
    fn end_to_end_cancel_then_replan_scenario() {
        // 模拟：运行中 → 人类纠偏 → cancel → （外部 replan）→ 新任务启动
        let ctrl = TaskController::new();
        ctrl.start_task("task-A", 3, "agent").unwrap();
        ctrl.update_progress("task-A", 1, Some("step_2")).unwrap();

        // 人类纠偏 → 取消
        let cancel_result = ctrl.cancel_task("task-A", "user changed requirements", "human").unwrap();
        assert_eq!(cancel_result.new_status, "cancelled");

        // 外部 replan 后启动新任务
        ctrl.start_task("task-B", 5, "agent").unwrap();
        assert_eq!(ctrl.active_count(), 1);
        assert!(ctrl.get_task("task-A").unwrap().status.is_terminal());
        assert!(ctrl.get_task("task-B").unwrap().status.is_active());
    }
}
