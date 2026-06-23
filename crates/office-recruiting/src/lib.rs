//! office-recruiting — AgentOS X 办公套件 · 招聘（recruiting）。
//!
//! 照 office-hr 范式建的招聘能力域（单租户·组织号取自 [`office_suite_core::InstanceContext`]
//! 实例级常量·删跨租户 WHERE 外壳）：
//!
//! - [`job`]：职位（状态机 draft→open→on_hold→closed）+ 招聘域统一错误 [`RecruitingError`] + schema 常量。
//! - [`candidate`]：候选人（阶段状态机 applied→screening→interview→offer→hired·任意非终态→rejected）。
//! - [`interview`]：面试轮次（result 状态机 pending→pass/fail·mode onsite/video/phone）。
//! - [`offer`]：offer（状态机 issued→accepted/declined/withdrawn）+ 录用转入职交接载荷。
//! - [`capability`]：招聘能力注册（agent 自知）。
//!
//! # schema 策略
//! 独立 `recruiting` schema（同内置 PG 进程·与 hr/office/fapiao/gating/memory 隔离）。各 store
//! 首启幂等 `ensure_schema`（与 `migrations/0001_recruiting_schema.sql` 一致）。
//!
//! # 跨域边界（诚实标）
//! `candidate.hire_handoff` 校 offer=accepted 后只**返 hr 建档载荷**（principal/department/position/
//! hire_date·来自 offer+candidate+job），**不直接写 hr schema**——跨域写由编排层转调
//! `office.hr.employee.manage` create。recruiting 不持有 hr schema 生命周期。
//!
//! # 诚实标
//! - 状态机 / 枚举 roundtrip 纯逻辑单测本机 cargo test 即跑；DB 集成测试需 PG（真链验证待宇 Linux）。
//! - sqlx 用运行时查询（非 query! 宏）·离线 cargo check 可过。

pub mod candidate;
pub mod capability;
pub mod interview;
pub mod job;
pub mod offer;

pub use candidate::{Candidate, CandidateStage, CandidateStore};
pub use capability::{capability_ids, register_recruiting_capabilities};
pub use interview::{Interview, InterviewMode, InterviewResult, InterviewStore};
pub use job::{Job, JobStatus, JobStore, RecruitingError, RECRUITING_SCHEMA};
pub use offer::{HireHandoff, Offer, OfferStatus, OfferStore};

// ── capability dispatch ───────────────────────────────────────────────────────

/// 招聘 capability 路由入口。
///
/// args 结构（各 cap 分开）：
/// - `office.recruiting.job.publish`（写）：`{"title":str, "department_id"?:str, "description"?:str, "headcount"?:i32}`
/// - `office.recruiting.job.manage`（写）：`{"job_id":str, "status":"draft"|"open"|"on_hold"|"closed"}`
/// - `office.recruiting.job.query`（读）：`{"action":"get"|"list", "job_id"?:str, "status"?:str, "limit"?:i64}`
/// - `office.recruiting.candidate.apply`（写）：`{"job_id":str, "name":str, "email"?:str, "phone"?:str, "resume_ref"?:str, "source"?:str}`
/// - `office.recruiting.candidate.screen`（写）：`{"candidate_id":str, "stage":"screening"|"interview"|"offer"|"hired"|"rejected"}`
/// - `office.recruiting.candidate.query`（读）：`{"action":"get"|"list_by_job", "candidate_id"?:str, "job_id"?:str, "stage"?:str, "limit"?:i64}`
/// - `office.recruiting.interview.schedule`（写）：`{"candidate_id":str, "round"?:i32, "scheduled_at":str(RFC3339), "interviewer_principal_id":str, "mode"?:"onsite"|"video"|"phone"}`
/// - `office.recruiting.interview.evaluate`（写）：`{"interview_id":str, "result":"pass"|"fail", "score"?:i32, "feedback"?:str}`
/// - `office.recruiting.offer.issue`（写·approval_required）：`{"candidate_id":str, "issued_by_principal_id":str, "salary"?:str, "start_date"?:str(YYYY-MM-DD), "terms"?:str}`
/// - `office.recruiting.offer.decide`（写）：`{"offer_id":str, "decision":"accepted"|"declined"|"withdrawn"}`
/// - `office.recruiting.candidate.hire_handoff`（写·approval_required）：`{"offer_id":str, "principal_id"?:str}` → 校 offer=accepted·返 hr 建档载荷（不写 hr）。
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use capability::capability_ids as ids;
    use candidate::{CandidateStage, CandidateStore};
    use interview::{InterviewMode, InterviewResult, InterviewStore};
    use job::{JobStatus, JobStore};
    use offer::{HireHandoff, OfferStatus, OfferStore};
    use office_suite_core::OfficeDispatchError;

    let pool = backend.pool().clone();

    match cap_id {
        // ── 发布职位 ──────────────────────────────────────────────────────────
        ids::JOB_PUBLISH => {
            let store = JobStore::new(pool, ctx);
            let title = args["title"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("title required".into()))?;
            let department_id = args["department_id"].as_str();
            let description = args["description"].as_str();
            let headcount = args["headcount"].as_i64().unwrap_or(1) as i32;
            let job = store
                .publish_job(title, department_id, description, headcount)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(job)?)
        }

        // ── 管理职位状态 ──────────────────────────────────────────────────────
        ids::JOB_MANAGE => {
            let store = JobStore::new(pool, ctx);
            let job_id = args["job_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("job_id required".into()))?;
            let status_str = args["status"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("status required".into()))?;
            let to = JobStatus::parse(status_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let job = store
                .set_job_status(job_id, to)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(job)?)
        }

        // ── 查询职位（读） ────────────────────────────────────────────────────
        ids::JOB_QUERY => {
            let store = JobStore::new(pool, ctx);
            let action = args["action"].as_str().unwrap_or("list");
            match action {
                "get" => {
                    let job_id = args["job_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("job_id required".into()))?;
                    let job = store
                        .get_job(job_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(job)?)
                }
                _ => {
                    let status = args["status"]
                        .as_str()
                        .map(JobStatus::parse)
                        .transpose()
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let limit = args["limit"].as_i64().unwrap_or(100);
                    let list = store
                        .list_jobs(status, limit)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
            }
        }

        // ── 候选人投递 ────────────────────────────────────────────────────────
        ids::CANDIDATE_APPLY => {
            let store = CandidateStore::new(pool, ctx);
            let job_id = args["job_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("job_id required".into()))?;
            let name = args["name"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("name required".into()))?;
            let email = args["email"].as_str();
            let phone = args["phone"].as_str();
            let resume_ref = args["resume_ref"].as_str();
            let source = args["source"].as_str();
            let cand = store
                .apply(job_id, name, email, phone, resume_ref, source)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(cand)?)
        }

        // ── 候选人筛选推进 / 淘汰 ─────────────────────────────────────────────
        ids::CANDIDATE_SCREEN => {
            let store = CandidateStore::new(pool, ctx);
            let candidate_id = args["candidate_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("candidate_id required".into()))?;
            let stage_str = args["stage"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("stage required".into()))?;
            let to = CandidateStage::parse(stage_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let cand = store
                .set_stage(candidate_id, to)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(cand)?)
        }

        // ── 查询候选人（读） ──────────────────────────────────────────────────
        ids::CANDIDATE_QUERY => {
            let store = CandidateStore::new(pool, ctx);
            let action = args["action"].as_str().unwrap_or("list_by_job");
            match action {
                "get" => {
                    let candidate_id = args["candidate_id"].as_str().ok_or_else(|| {
                        OfficeDispatchError::Validation("candidate_id required".into())
                    })?;
                    let cand = store
                        .get_candidate(candidate_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(cand)?)
                }
                _ => {
                    let job_id = args["job_id"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("job_id required".into()))?;
                    let stage = args["stage"]
                        .as_str()
                        .map(CandidateStage::parse)
                        .transpose()
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let limit = args["limit"].as_i64().unwrap_or(100);
                    let list = store
                        .list_by_job(job_id, stage, limit)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
            }
        }

        // ── 安排面试 ──────────────────────────────────────────────────────────
        ids::INTERVIEW_SCHEDULE => {
            let store = InterviewStore::new(pool, ctx);
            let candidate_id = args["candidate_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("candidate_id required".into()))?;
            let round = args["round"].as_i64().unwrap_or(1) as i32;
            let scheduled_str = args["scheduled_at"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("scheduled_at required".into()))?;
            let scheduled_at = chrono::DateTime::parse_from_rfc3339(scheduled_str)
                .map(|dt| dt.with_timezone(&chrono::Utc))
                .map_err(|e| OfficeDispatchError::Validation(format!("scheduled_at: {e}")))?;
            let interviewer_principal_id = args["interviewer_principal_id"].as_str().ok_or_else(|| {
                OfficeDispatchError::Validation("interviewer_principal_id required".into())
            })?;
            let mode_str = args["mode"].as_str().unwrap_or("onsite");
            let mode = InterviewMode::parse(mode_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let intv = store
                .schedule(candidate_id, round, scheduled_at, interviewer_principal_id, mode)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(intv)?)
        }

        // ── 评估面试 ──────────────────────────────────────────────────────────
        ids::INTERVIEW_EVALUATE => {
            let store = InterviewStore::new(pool, ctx);
            let interview_id = args["interview_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("interview_id required".into()))?;
            let result_str = args["result"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("result required".into()))?;
            let result = InterviewResult::parse(result_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let score = args["score"].as_i64().map(|v| v as i32);
            let feedback = args["feedback"].as_str();
            let intv = store
                .evaluate(interview_id, result, score, feedback)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(intv)?)
        }

        // ── 发放 offer（approval_required·门由 main.rs 管·此处只执行） ─────────
        ids::OFFER_ISSUE => {
            let store = OfferStore::new(pool, ctx);
            let candidate_id = args["candidate_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("candidate_id required".into()))?;
            let issued_by_principal_id = args["issued_by_principal_id"].as_str().ok_or_else(|| {
                OfficeDispatchError::Validation("issued_by_principal_id required".into())
            })?;
            let salary = args["salary"].as_str();
            let start_date = args["start_date"]
                .as_str()
                .map(|s| {
                    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|e| OfficeDispatchError::Validation(format!("start_date: {e}")))
                })
                .transpose()?;
            let terms = args["terms"].as_str();
            let offer = store
                .issue(candidate_id, issued_by_principal_id, salary, start_date, terms)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(offer)?)
        }

        // ── 裁决 offer ────────────────────────────────────────────────────────
        ids::OFFER_DECIDE => {
            let store = OfferStore::new(pool, ctx);
            let offer_id = args["offer_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("offer_id required".into()))?;
            let decision_str = args["decision"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("decision required".into()))?;
            let to = OfferStatus::parse(decision_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let offer = store
                .decide(offer_id, to)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(offer)?)
        }

        // ── 录用转入职交接（approval_required·校 offer=accepted·返 hr 载荷·不写 hr） ──
        ids::CANDIDATE_HIRE_HANDOFF => {
            let offer_store = OfferStore::new(pool.clone(), ctx);
            let candidate_store = CandidateStore::new(pool.clone(), ctx);
            let job_store = JobStore::new(pool, ctx);
            let offer_id = args["offer_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("offer_id required".into()))?;
            let offer = offer_store
                .get_offer(offer_id)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            // 必须 offer=accepted 才能转入职。
            if offer.status != OfferStatus::Accepted {
                return Err(OfficeDispatchError::Validation(format!(
                    "hire_handoff requires offer accepted, current: {}",
                    offer.status.as_str()
                )));
            }
            let candidate = candidate_store
                .get_candidate(&offer.candidate_id)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            let job = job_store
                .get_job(&candidate.job_id)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            let handoff = HireHandoff {
                candidate_id: candidate.candidate_id.clone(),
                offer_id: offer.offer_id.clone(),
                // principal 由编排层提供（候选人入职前可能无 principal·需先建身份）。
                principal_id: args["principal_id"].as_str().map(ToOwned::to_owned),
                name: candidate.name.clone(),
                department_id: job.department_id.clone(),
                position: Some(job.title.clone()),
                hire_date: offer.start_date,
            };
            Ok(serde_json::to_value(handoff)?)
        }

        _ => Err(office_suite_core::OfficeDispatchError::UnknownCapability(
            cap_id.to_string(),
        )),
    }
}
