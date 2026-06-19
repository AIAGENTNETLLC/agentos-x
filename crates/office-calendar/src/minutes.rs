//! 会议纪要 + 任务提取（calendar schema）。
//!
//! 从 EOS `enterprise_meetings.minutes_doc_id` / `extracted_task_ids`（migration 0020/0077）
//! 提取重塑单租户。纪要文本本身存文档库（`minutes_doc_id` 指针·见外部 BookStack）；
//! 本模块负责：把纪要中的 action item 提取为待办，并把生成的 task id 回挂到会议 `extracted_task_ids`。
//!
//! # 任务提取算法（纯 Rust·可脱库单测）
//! 行级扫描：以中文/英文 action 标记（`[ ]` / `- [ ]` / `TODO` / `待办` / `行动项` / `@负责人`）
//! 起头的行被识别为 action item。提取出标题 + 可选负责人（`@xxx`）+ 可选截止（`due:YYYY-MM-DD`）。
//! 真实 NLP/LLM 抽取是后续批次（见 RISK），本算法是确定性规则版兜底。

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::calendar::{CalendarError, CalendarStore, CALENDAR_SCHEMA};

/// 从纪要文本提取出的一条待办（尚未落库的领域对象）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedActionItem {
    /// 待办标题（去掉标记前缀 + @负责人 + due 后的正文）。
    pub title: String,
    /// 负责人 principal（`@` 后的标识·无则 None）。
    pub assignee: Option<String>,
    /// 截止日期（`due:YYYY-MM-DD`·解析失败则 None）。
    pub due_date: Option<NaiveDate>,
}

/// 落库后的一条会议提取任务。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingTask {
    pub task_id: String,
    pub meeting_id: String,
    pub organization_id: String,
    pub title: String,
    pub assignee: Option<String>,
    pub due_date: Option<NaiveDate>,
    pub created_at: DateTime<Utc>,
}

/// 行级规则提取：从纪要全文提取 action item 列表（纯函数·确定性·可脱库单测）。
///
/// 识别为 action item 的行（前缀去空白后）：
/// - `[ ]` / `- [ ]` / `* [ ]`（markdown 复选框·未勾选）
/// - `TODO:` / `TODO ` （不分大小写）
/// - `待办：` / `待办:` / `行动项：` / `行动项:`
/// 行内可带 `@负责人` 与 `due:2026-06-20`，提取后从标题剔除。
pub fn extract_action_items(minutes_text: &str) -> Vec<ExtractedActionItem> {
    let mut items = Vec::new();
    for raw_line in minutes_text.lines() {
        let line = raw_line.trim();
        let Some(body) = strip_action_prefix(line) else {
            continue;
        };
        let body = body.trim();
        if body.is_empty() {
            continue;
        }
        let (title, assignee, due_date) = parse_tokens(body);
        if title.is_empty() {
            continue;
        }
        items.push(ExtractedActionItem {
            title,
            assignee,
            due_date,
        });
    }
    items
}

/// 剥离 action 行前缀；非 action 行返回 None。
fn strip_action_prefix(line: &str) -> Option<&str> {
    // markdown 复选框：可带 - / * 列表符。
    for marker in ["- [ ]", "* [ ]", "[ ]"] {
        if let Some(rest) = line.strip_prefix(marker) {
            return Some(rest);
        }
    }
    // 中文标记。
    for marker in ["待办：", "待办:", "行动项：", "行动项:"] {
        if let Some(rest) = line.strip_prefix(marker) {
            return Some(rest);
        }
    }
    // 英文 TODO（不分大小写·只认行首）。
    let lower = line.to_ascii_lowercase();
    if let Some(stripped) = lower.strip_prefix("todo") {
        // 取原串对应位置（todo 是 ascii·长度固定 4）。
        let rest = &line[4..];
        let rest = rest.strip_prefix(':').unwrap_or(rest);
        // 确认 todo 后是分隔符（: 或空白），避免误吞 "todolist"。
        if stripped.starts_with(':') || stripped.starts_with(char::is_whitespace) {
            return Some(rest);
        }
    }
    None
}

/// 从正文分离 `@负责人`、`due:YYYY-MM-DD`，剩余为标题。
fn parse_tokens(body: &str) -> (String, Option<String>, Option<NaiveDate>) {
    let mut assignee = None;
    let mut due_date = None;
    let mut title_tokens = Vec::new();
    for token in body.split_whitespace() {
        if let Some(name) = token.strip_prefix('@') {
            if !name.is_empty() && assignee.is_none() {
                assignee = Some(name.to_string());
                continue;
            }
        }
        if let Some(date_str) = token.strip_prefix("due:") {
            if let Ok(d) = NaiveDate::parse_from_str(date_str, "%Y-%m-%d") {
                due_date = Some(d);
                continue;
            }
        }
        title_tokens.push(token);
    }
    (title_tokens.join(" "), assignee, due_date)
}

impl CalendarStore {
    /// 设置会议纪要文档指针（纪要正文存外部文档库·这里只挂 doc id）。
    pub async fn set_minutes_doc(
        &self,
        meeting_id: &str,
        minutes_doc_id: &str,
    ) -> Result<(), CalendarError> {
        sqlx::query(&format!(
            "UPDATE {CALENDAR_SCHEMA}.meetings
             SET minutes_doc_id = $1, updated_at = $2
             WHERE meeting_id = $3 AND organization_id = $4"
        ))
        .bind(minutes_doc_id)
        .bind(Utc::now())
        .bind(meeting_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 从纪要文本提取 action item 并落库为会议任务，task id 回挂到会议 extracted_task_ids。
    ///
    /// 返回落库后的任务列表。提取算法见 [`extract_action_items`]（确定性规则版）。
    pub async fn extract_tasks_from_minutes(
        &self,
        meeting_id: &str,
        minutes_text: &str,
    ) -> Result<Vec<MeetingTask>, CalendarError> {
        let items = extract_action_items(minutes_text);
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let now = Utc::now();
        let mut tasks = Vec::with_capacity(items.len());
        let mut tx = self.pool.begin().await?;
        for item in items {
            let task_id = format!("mtsk-{}", Uuid::new_v4());
            sqlx::query(&format!(
                "INSERT INTO {CALENDAR_SCHEMA}.meeting_tasks
                    (task_id, meeting_id, organization_id, title, assignee, due_date, created_at)
                 VALUES ($1,$2,$3,$4,$5,$6,$7)"
            ))
            .bind(&task_id)
            .bind(meeting_id)
            .bind(&self.organization_id)
            .bind(&item.title)
            .bind(&item.assignee)
            .bind(item.due_date)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            tasks.push(MeetingTask {
                task_id,
                meeting_id: meeting_id.to_string(),
                organization_id: self.organization_id.clone(),
                title: item.title,
                assignee: item.assignee,
                due_date: item.due_date,
                created_at: now,
            });
        }
        // 回挂 task id 到会议 extracted_task_ids（覆盖式·重塑 0077）。
        let ids: Vec<&str> = tasks.iter().map(|t| t.task_id.as_str()).collect();
        let ids_json = serde_json::to_value(&ids).unwrap_or(serde_json::json!([]));
        sqlx::query(&format!(
            "UPDATE {CALENDAR_SCHEMA}.meetings
             SET extracted_task_ids = $1, updated_at = $2
             WHERE meeting_id = $3 AND organization_id = $4"
        ))
        .bind(&ids_json)
        .bind(now)
        .bind(meeting_id)
        .bind(&self.organization_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(tasks)
    }

    /// 列出某会议提取出的任务（按创建时间升序）。
    pub async fn list_meeting_tasks(
        &self,
        meeting_id: &str,
    ) -> Result<Vec<MeetingTask>, CalendarError> {
        let rows: Vec<MeetingTaskRow> = sqlx::query_as(&format!(
            "SELECT task_id, meeting_id, organization_id, title, assignee, due_date, created_at
             FROM {CALENDAR_SCHEMA}.meeting_tasks
             WHERE meeting_id = $1 AND organization_id = $2
             ORDER BY created_at ASC"
        ))
        .bind(meeting_id)
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(MeetingTaskRow::into_domain).collect())
    }
}

#[derive(sqlx::FromRow)]
struct MeetingTaskRow {
    task_id: String,
    meeting_id: String,
    organization_id: String,
    title: String,
    assignee: Option<String>,
    due_date: Option<NaiveDate>,
    created_at: DateTime<Utc>,
}

impl MeetingTaskRow {
    fn into_domain(self) -> MeetingTask {
        MeetingTask {
            task_id: self.task_id,
            meeting_id: self.meeting_id,
            organization_id: self.organization_id,
            title: self.title,
            assignee: self.assignee,
            due_date: self.due_date,
            created_at: self.created_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_markdown_checkbox_items() {
        let text = "会议纪要\n- [ ] 修复登录 bug\n* [ ] 部署到宇\n普通行不提取\n[ ] 写测试";
        let items = extract_action_items(text);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].title, "修复登录 bug");
        assert_eq!(items[1].title, "部署到宇");
        assert_eq!(items[2].title, "写测试");
    }

    #[test]
    fn extracts_chinese_and_todo_markers() {
        let text = "待办：联系供应商\n行动项: 整理预算\nTODO: ship release\nTODO write docs";
        let items = extract_action_items(text);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].title, "联系供应商");
        assert_eq!(items[1].title, "整理预算");
        assert_eq!(items[2].title, "ship release");
        assert_eq!(items[3].title, "write docs");
    }

    #[test]
    fn parses_assignee_and_due() {
        let text = "- [ ] @kent 评审方案 due:2026-06-20";
        let items = extract_action_items(text);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "评审方案");
        assert_eq!(items[0].assignee.as_deref(), Some("kent"));
        assert_eq!(
            items[0].due_date,
            Some(NaiveDate::from_ymd_opt(2026, 6, 20).unwrap())
        );
    }

    #[test]
    fn invalid_due_kept_in_title() {
        let text = "- [ ] 修 bug due:not-a-date";
        let items = extract_action_items(text);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].due_date, None);
        assert!(items[0].title.contains("due:not-a-date"));
    }

    #[test]
    fn ignores_non_action_lines_and_empty_bodies() {
        let text = "标题\n这是正文段落\ntodolist 不是 todo\n- [ ]   \n";
        let items = extract_action_items(text);
        // todolist 不被误吞；空 body 复选框被忽略。
        assert!(items.is_empty());
    }
}
