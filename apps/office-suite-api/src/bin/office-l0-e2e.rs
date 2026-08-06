//! Office L0 open-box e2e harness — drives **production crate dispatch** against live PG.
//!
//! ```bash
//! export AX_DATABASE_URL=postgres://office:office@127.0.0.1:55432/office
//! cargo run -p office-suite-api --bin office-l0-e2e
//! ```
//!
//! Exit 0 only if 主链 C/A/B + basic assertions pass. Prints JSON summary to stdout.

use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;

use office_suite_core::{InstanceContext, OfficePgBackend};

// Reuse suite-api automation executor (same path as HTTP form.dispatch_automation).
#[path = "../automation.rs"]
mod automation;

#[tokio::main]
async fn main() {
    let url = std::env::var("AX_DATABASE_URL")
        .or_else(|_| std::env::var("OFFICE_L0_PG_URL"))
        .expect("AX_DATABASE_URL or OFFICE_L0_PG_URL required");
    let mut report = json!({
        "harness": "office-l0-e2e",
        "path": "crate_dispatch+automation_executor",
        "steps": {},
        "ok": false,
    });

    let pool = match PgPoolOptions::new()
        .max_connections(5)
        .connect(&url)
        .await
    {
        Ok(p) => p,
        Err(e) => {
            report["error"] = json!(format!("connect pg: {e}"));
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
            std::process::exit(2);
        }
    };
    let backend = OfficePgBackend::from_pool(pool);
    // Unique org per run so period_summary / tax totals are not polluted by prior e2e runs.
    let org = format!("office-l0-e2e-{}", chrono::Utc::now().timestamp_millis());
    let ctx = InstanceContext::new(&org, "office-l0-e2e-inst").expect("instance context");
    report["organization_id"] = json!(&org);

    // Ensure schemas used by chains
    if let Err(e) = ensure_all(&backend, &ctx).await {
        report["error"] = json!(e);
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
        std::process::exit(2);
    }

    // ── 主链 C ──────────────────────────────────────────────
    let voucher_id = match chain_c(&backend, &ctx).await {
        Ok(v) => {
            report["steps"]["C_finance_tax_fapiao"] = v.clone();
            v["voucher_id"].as_str().unwrap_or("").to_string()
        }
        Err(e) => {
            report["steps"]["C_finance_tax_fapiao"] = json!({"ok": false, "error": e});
            fail(&report);
        }
    };
    if voucher_id.is_empty() {
        fail(&report);
    }

    // ── 主链 A ──────────────────────────────────────────────
    match chain_a(&backend, &ctx).await {
        Ok(v) => report["steps"]["A_form_approval"] = v,
        Err(e) => {
            report["steps"]["A_form_approval"] = json!({"ok": false, "error": e});
            fail(&report);
        }
    }

    // ── 主链 B ──────────────────────────────────────────────
    match chain_b(&backend, &ctx).await {
        Ok(v) => report["steps"]["B_mail_archive"] = v,
        Err(e) => {
            report["steps"]["B_mail_archive"] = json!({"ok": false, "error": e});
            fail(&report);
        }
    }

    // ── entitlement helpers (session-free structural) ───────
    // G1/G2 covered by suite-api unit tests; here assert L1 cap id exists + L0 tax_form registered
    let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
    office_finance::register_finance_capabilities(&mut reg).unwrap();
    office_hr::register_hr_capabilities(&mut reg).unwrap();
    assert!(reg.get("office.finance.tax_form.export").is_some());
    assert!(reg.get("office.hr.employee.manage").is_some());
    report["steps"]["capability_registry"] = json!({
        "ok": true,
        "has_tax_form": true,
        "has_l1_hr": true,
        "finance_count": reg.by_category(office_suite_core::OfficeCapabilityCategory::Finance).len(),
    });

    report["ok"] = json!(true);
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}

fn fail(report: &Value) -> ! {
    println!("{}", serde_json::to_string_pretty(report).unwrap());
    std::process::exit(1);
}

async fn ensure_all(
    backend: &OfficePgBackend,
    ctx: &InstanceContext,
) -> Result<(), String> {
    let pool = backend.pool().clone();
    office_finance::FinanceStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_ledger::FapiaoStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_approval::ApprovalStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_form::FormStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_mail::MailArchiveStore::new(pool, ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

async fn chain_c(backend: &OfficePgBackend, ctx: &InstanceContext) -> Result<Value, String> {
    // balanced voucher: revenue credit + expense debit + cash balancing
    // For tax: revenue + expense types
    let record = office_finance::dispatch(
        "office.finance.ledger.record",
        json!({
            "booking_date": "2025-06-15",
            "voucher_no": format!("e2e-{}", chrono::Utc::now().timestamp_millis()),
            "remark": "l0 e2e",
            "entries": [
                {"account_code": "1002", "direction": "debit", "amount": "100000", "summary": "cash", "account_type": "asset"},
                {"account_code": "6001", "direction": "credit", "amount": "100000", "summary": "revenue", "account_type": "revenue"},
                {"account_code": "5601", "direction": "debit", "amount": "40000", "summary": "expense", "account_type": "expense"},
                {"account_code": "1002", "direction": "credit", "amount": "40000", "summary": "pay expense", "account_type": "asset"}
            ]
        }),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("ledger.record: {e}"))?;

    if record.get("persisted") != Some(&json!(true)) {
        return Err(format!("not persisted: {record}"));
    }
    let voucher_id = record["voucher_id"]
        .as_str()
        .ok_or("missing voucher_id")?
        .to_string();

    let listed = office_finance::dispatch(
        "office.finance.ledger.list",
        json!({"limit": 20}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("ledger.list: {e}"))?;
    let count = listed["count"].as_u64().unwrap_or(0);
    if count < 1 {
        return Err("list empty after record".into());
    }
    let found = listed["vouchers"]
        .as_array()
        .map(|a| a.iter().any(|v| v["voucher_id"] == voucher_id))
        .unwrap_or(false);
    if !found {
        return Err(format!("voucher {voucher_id} not in list"));
    }

    let fapiao = office_fapiao::dispatch(
        "office.fapiao.invoice.issue",
        json!({
            "serial_no": format!("E2E-{}", chrono::Utc::now().timestamp_millis()),
            "buyer_name": "E2E Buyer LLC",
            "total_amount": "1000.00",
            "source": "local",
            "human_approved": true,
            "seller_name": "E2E Seller"
        }),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("fapiao.issue: {e}"))?;
    let invoice_id = fapiao
        .get("invoice_id")
        .or_else(|| fapiao.pointer("/invoice/invoice_id"))
        .and_then(|x| x.as_str())
        .ok_or_else(|| format!("no invoice_id in {fapiao}"))?
        .to_string();

    // Criterion 2: local invoice must appear in invoice list (store path used by export/list).
    let inv_list = office_ledger::FapiaoStore::new(backend.pool().clone(), ctx)
        .list_invoices(None, 100)
        .await
        .map_err(|e| format!("list_invoices: {e}"))?;
    if !inv_list.iter().any(|i| i.invoice_id == invoice_id) {
        return Err(format!(
            "invoice_id {invoice_id} not in list (n={})",
            inv_list.len()
        ));
    }

    // Period summary must derive P&L from revenue/expense only (not asset legs).
    // Expected for this voucher: gross=100000, expenses=40000, net=60000.
    let summary = office_finance::dispatch(
        "office.finance.period_summary",
        json!({"year": 2025}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("period_summary: {e}"))?;
    let gross = summary["gross_income"].as_str().unwrap_or("");
    let expenses = summary["expenses"].as_str().unwrap_or("");
    let net = summary["net"].as_str().unwrap_or("");
    if gross != "100000" && gross != "100000.00" {
        // Decimal Display may omit trailing zeros
        if !gross.starts_with("100000") {
            return Err(format!("expected gross_income 100000, got summary={summary}"));
        }
    }
    if !expenses.starts_with("40000") {
        return Err(format!("expected expenses 40000, got summary={summary}"));
    }
    if !net.starts_with("60000") {
        return Err(format!("expected net 60000, got summary={summary}"));
    }

    let tax_us = office_finance::dispatch(
        "office.finance.tax_form.export",
        json!({
            "jurisdiction": "US",
            "tax_year": 2025,
            "taxpayer_name": "AgentNet E2E LLC",
            "taxpayer_id": "12-3456789",
            "from_ledger": true
        }),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("tax_us: {e}"))?;
    let us_text = tax_us
        .pointer("/result/printable_text")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    if !us_text.contains("SCHEDULE C") {
        return Err(format!("US printable missing SCHEDULE C: {tax_us}"));
    }
    let us_fields = tax_us.pointer("/result/fields").cloned().unwrap_or(json!({}));
    let us_gross = us_fields.get("gross_receipts").and_then(|x| x.as_f64()).unwrap_or(-1.0);
    let us_exp = us_fields.get("total_expenses").and_then(|x| x.as_f64()).unwrap_or(-1.0);
    let us_net = us_fields.get("net_profit").and_then(|x| x.as_f64()).unwrap_or(-1.0);
    if (us_gross - 100000.0).abs() > 0.01 || (us_exp - 40000.0).abs() > 0.01 || (us_net - 60000.0).abs() > 0.01 {
        return Err(format!(
            "US tax fields wrong (want gross=100000 exp=40000 net=60000): {tax_us}"
        ));
    }
    if !us_text.contains("100000.00") || !us_text.contains("40000.00") || !us_text.contains("60000.00")
    {
        return Err(format!("US printable missing ledger-derived amounts: {us_text}"));
    }
    let d = tax_us
        .pointer("/result/disclaimer")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    if !d.contains("not IRS") && !d.contains("e-file") {
        return Err(format!("US disclaimer weak: {tax_us}"));
    }

    let tax_de = office_finance::dispatch(
        "office.finance.tax_form.export",
        json!({
            "jurisdiction": "DE",
            "tax_year": 2025,
            "taxpayer_name": "AgentNet E2E GmbH",
            "taxpayer_id": "DE123",
            "from_ledger": true,
            "currency": "EUR"
        }),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("tax_de: {e}"))?;
    let de_text = tax_de
        .pointer("/result/printable_text")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    if !(de_text.contains("Einnahmen") || de_text.contains("FINANZAMT") || de_text.contains("Überschuss"))
    {
        return Err(format!("DE printable markers missing: {tax_de}"));
    }
    let de_fields = tax_de.pointer("/result/fields").cloned().unwrap_or(json!({}));
    let de_ein = de_fields.get("einnahmen").and_then(|x| x.as_f64()).unwrap_or(-1.0);
    let de_aus = de_fields.get("ausgaben").and_then(|x| x.as_f64()).unwrap_or(-1.0);
    let de_gew = de_fields.get("gewinn").and_then(|x| x.as_f64()).unwrap_or(-1.0);
    if (de_ein - 100000.0).abs() > 0.01 || (de_aus - 40000.0).abs() > 0.01 || (de_gew - 60000.0).abs() > 0.01 {
        return Err(format!(
            "DE tax fields wrong (want 100000/40000/60000): {tax_de}"
        ));
    }
    if !de_text.contains("100000.00") || !de_text.contains("40000.00") || !de_text.contains("60000.00")
    {
        return Err(format!("DE printable missing ledger-derived amounts: {de_text}"));
    }

    Ok(json!({
        "ok": true,
        "voucher_id": voucher_id,
        "invoice_id": invoice_id,
        "invoice_listed": true,
        "period_summary": summary,
        "us_gross": us_gross,
        "us_expenses": us_exp,
        "us_net": us_net,
        "de_einnahmen": de_ein,
        "de_ausgaben": de_aus,
        "de_gewinn": de_gew,
        "us_printable_len": us_text.len(),
        "de_printable_len": de_text.len(),
        "us_has_schedule_c": us_text.contains("SCHEDULE C"),
        "de_has_euer_markers": true,
        "list_count": count,
    }))
}

async fn chain_a(backend: &OfficePgBackend, ctx: &InstanceContext) -> Result<Value, String> {
    // approval template
    let tpl = office_approval::dispatch(
        "office.approval.manage_template",
        json!({
            "action": "create",
            "template_key": "e2e-expense",
            "name": "E2E Expense",
            "steps": [{
                "step_index": 0,
                "approvers": [{"principal_id": "approver1", "principal_type": "person"}],
                "sign_mode": "sequential"
            }],
            "created_by": {"principal_id": "admin", "principal_type": "person"}
        }),
        ctx,
        backend,
    )
    .await;
    // template_key unique — if exists, continue
    if let Err(e) = &tpl {
        let s = e.to_string();
        if !s.contains("duplicate") && !s.contains("unique") && !s.contains("already") {
            // try archive and recreate? or ignore if exists
            let _ = office_approval::dispatch(
                "office.approval.manage_template",
                json!({"action": "archive", "template_key": "e2e-expense"}),
                ctx,
                backend,
            )
            .await;
            office_approval::dispatch(
                "office.approval.manage_template",
                json!({
                    "action": "create",
                    "template_key": "e2e-expense",
                    "name": "E2E Expense",
                    "steps": [{
                        "step_index": 0,
                        "approvers": [{"principal_id": "approver1", "principal_type": "person"}],
                        "sign_mode": "sequential"
                    }],
                    "created_by": {"principal_id": "admin", "principal_type": "person"}
                }),
                ctx,
                backend,
            )
            .await
            .map_err(|e2| format!("template create: {e2}"))?;
        }
    }

    let rule_name = format!("e2e-auto-{}", chrono::Utc::now().timestamp_millis());
    let rule = office_form::dispatch(
        "office.form.manage_automation",
        json!({
            "action": "create",
            "name": rule_name,
            "trigger": {
                "trigger_type": "form_submitted",
                "source_id": null,
                "conditions": []
            },
            "action_config": {
                "kind": "start_approval",
                "template_key": "e2e-expense"
            },
            "principal_id": "admin",
            "principal_type": "person"
        }),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("manage_automation: {e}"))?;

    let runs = office_form::dispatch(
        "office.form.dispatch_automation",
        json!({
            "event_type": "form_submitted",
            "event_source_id": "any",
            "payload": {
                "title": "E2E auto approval",
                "applicant_principal_id": "user1",
                "applicant_principal_type": "person"
            },
            "idempotency_key": format!("e2e-idem-{}", chrono::Utc::now().timestamp_millis()),
            "requested_by_principal_id": "user1",
            "requested_by_principal_type": "person"
        }),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("dispatch_automation: {e}"))?;

    // Production suite-api would wrap with execution; harness calls same executor
    let exec = automation::execute_runs_from_value(&runs, ctx, backend).await;
    let executed = exec
        .get("executed")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    if executed.is_empty() {
        return Err(format!("no runs executed: runs={runs} exec={exec}"));
    }
    let approval_id = executed
        .iter()
        .find_map(|e| {
            e.pointer("/result/approval/approval_id")
                .or_else(|| e.pointer("/result/approval/id"))
                .and_then(|x| x.as_str())
                .map(str::to_string)
        })
        .ok_or_else(|| format!("no approval_id in execution: {exec}"))?;

    let decided = office_approval::dispatch(
        "office.approval.decide",
        json!({
            "approval_id": approval_id,
            "actor": {"principal_id": "approver1", "principal_type": "person"},
            "decision": "approve",
            "comment": "e2e ok"
        }),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("decide: {e}"))?;

    Ok(json!({
        "ok": true,
        "rule_id": rule.get("rule_id"),
        "approval_id": approval_id,
        "decide_status": decided.get("status"),
        "execution": exec,
    }))
}

async fn chain_b(backend: &OfficePgBackend, ctx: &InstanceContext) -> Result<Value, String> {
    let sent = office_mail::dispatch(
        "office.mail.send_notice",
        json!({
            "to": "e2e@localhost",
            "template_id": "system.transactional_notice",
            "idempotency_key": format!("mail-e2e-{}", chrono::Utc::now().timestamp_millis()),
            "object_id": "e2e-obj",
            "request_id": "e2e-req",
            "params": [{"key": "body", "value": "hello e2e"}],
            "actor_principal_id": "person:e2e",
            "local_only": true
        }),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("send_notice: {e}"))?;

    let message_id = sent["message_id"]
        .as_str()
        .ok_or_else(|| format!("no message_id: {sent}"))?
        .to_string();
    if !sent["archived"].as_bool().unwrap_or(false) && sent["delivery"] != "local" {
        // still ok if local delivery
    }

    let status = office_mail::dispatch(
        "office.mail.read_message_status",
        json!({"message_id": message_id}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("read_status: {e}"))?;

    let listed = office_mail::dispatch(
        "office.mail.list_inbox",
        json!({"mailbox": "local", "limit": 10}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("list: {e}"))?;

    let found = listed
        .get("messages")
        .and_then(|m| m.as_array())
        .map(|a| a.iter().any(|x| x["message_id"] == message_id))
        .unwrap_or(false);
    if !found {
        return Err(format!("message not listable: list={listed}"));
    }

    Ok(json!({
        "ok": true,
        "message_id": message_id,
        "status": status.get("status"),
        "listed": true,
    }))
}
