//! 表单自动化执行器（P2 · BP-A1）：queued run → StartApproval / Notify / CreateRecord / Webhook。

use office_form::model::{AutomationAction, PrincipalRef as FormPrincipal};
use office_form::FormStore;
use office_suite_core::{InstanceContext, OfficeDispatchError, OfficePgBackend};
use serde_json::json;

/// 执行一批已入队 run（通常来自 form.dispatch_automation 返回值）。
pub async fn execute_runs_from_value(
    runs_val: &serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> serde_json::Value {
    let Some(arr) = runs_val.as_array() else {
        return json!({ "executed": [], "note": "no runs array" });
    };
    let store = FormStore::new(backend.pool().clone(), ctx);
    let mut results = Vec::new();
    for run in arr {
        let Some(run_id) = run.get("run_id").and_then(|x| x.as_str()) else {
            continue;
        };
        let Some(rule_id) = run.get("rule_id").and_then(|x| x.as_str()) else {
            continue;
        };
        match execute_one_run(&store, run_id, rule_id, run, ctx, backend).await {
            Ok(v) => results.push(v),
            Err(e) => {
                let _ = store.fail_run(run_id, &e.to_string()).await;
                results.push(json!({
                    "run_id": run_id,
                    "status": "failed",
                    "error": e.to_string(),
                }));
            }
        }
    }
    json!({ "executed": results, "count": results.len() })
}

async fn execute_one_run(
    store: &FormStore,
    run_id: &str,
    rule_id: &str,
    run: &serde_json::Value,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    store
        .start_run(run_id)
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
    let rule = store
        .get_rule(rule_id)
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
    let payload = run
        .get("trigger_payload")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let result = match &rule.action {
        AutomationAction::StartApproval { template_key } => {
            let title = payload
                .get("title")
                .and_then(|x| x.as_str())
                .unwrap_or("form automation approval");
            let applicant_id = payload
                .get("applicant_principal_id")
                .or_else(|| run.get("requested_by_principal_id"))
                .and_then(|x| x.as_str())
                .unwrap_or("system");
            let applicant_type = payload
                .get("applicant_principal_type")
                .or_else(|| run.get("requested_by_principal_type"))
                .and_then(|x| x.as_str())
                .unwrap_or("agent");
            let args = json!({
                "template_key": template_key,
                "title": title,
                "applicant": {
                    "principal_id": applicant_id,
                    "principal_type": applicant_type,
                },
                "form_data": payload,
            });
            let inst = office_approval::dispatch(
                "office.approval.submit",
                args,
                ctx,
                backend,
            )
            .await?;
            json!({ "action": "start_approval", "template_key": template_key, "approval": inst })
        }
        AutomationAction::Notify { to, message } => {
            let key = format!("auto-notify-{}", run_id);
            let args = json!({
                "to": to,
                "template_id": "system.transactional_notice",
                "idempotency_key": key,
                "object_id": run_id,
                "request_id": run_id,
                "params": [{ "key": "body", "value": message }],
                "actor_principal_id": "office-automation",
                "local_only": true,
            });
            let mail = office_mail::dispatch("office.mail.send_notice", args, ctx, backend).await?;
            json!({ "action": "notify", "to": to, "mail": mail })
        }
        AutomationAction::CreateRecord { model_id } => {
            let data = payload.get("data").cloned().unwrap_or(payload.clone());
            let args = json!({
                "model_id": model_id,
                "data": data,
                "created_by_principal_id": "office-automation",
                "created_by_principal_type": "agent",
            });
            let rec = office_form::dispatch("office.form.write_record", args, ctx, backend).await?;
            json!({ "action": "create_record", "model_id": model_id, "record": rec })
        }
        AutomationAction::Webhook { url } => {
            // 默认不外发 HTTP（安全）；仅记录意图
            json!({
                "action": "webhook",
                "url": url,
                "status": "skipped_local_policy",
                "note": "Webhook 外呼默认关闭；需显式运维开关后再启用",
            })
        }
    };

    store
        .complete_run(run_id, result.clone())
        .await
        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
    Ok(json!({
        "run_id": run_id,
        "status": "succeeded",
        "result": result,
    }))
}

/// 审批催办：落本地邮件档案通知（BP-A3）。
#[allow(dead_code)]
pub async fn remind_via_mail_archive(
    approval_id: &str,
    to: &str,
    ctx: &InstanceContext,
    backend: &OfficePgBackend,
) -> Result<serde_json::Value, OfficeDispatchError> {
    let args = json!({
        "to": to,
        "template_id": "system.transactional_notice",
        "idempotency_key": format!("remind-{approval_id}"),
        "object_id": approval_id,
        "request_id": format!("remind-{approval_id}"),
        "params": [{ "key": "body", "value": format!("Approval reminder: {approval_id}") }],
        "actor_principal_id": "office-approval",
        "local_only": true,
    });
    office_mail::dispatch("office.mail.send_notice", args, ctx, backend).await
}

// silence unused import if PrincipalRef unused
#[allow(dead_code)]
fn _use_form_principal() {
    let _ = FormPrincipal::new("a", "human");
}
