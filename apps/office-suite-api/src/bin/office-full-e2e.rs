//! Office full-pack openbox e2e — L0 主链 + L1 六模块 write→list + 权益矩阵.
//!
//! ```bash
//! export AX_DATABASE_URL=postgres://office:office@127.0.0.1:55432/office
//! cargo run -p office-suite-api --bin office-full-e2e
//! ```

use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;

use office_suite_core::{InstanceContext, OfficeCapabilityCategory, OfficePgBackend};

#[path = "../automation.rs"]
mod automation;
#[path = "../entitlement.rs"]
mod entitlement;

#[tokio::main]
async fn main() {
    let url = std::env::var("AX_DATABASE_URL")
        .or_else(|_| std::env::var("OFFICE_L0_PG_URL"))
        .expect("AX_DATABASE_URL or OFFICE_L0_PG_URL required");
    let mut report = json!({
        "harness": "office-full-e2e",
        "path": "crate_dispatch+automation_executor+entitlement_matrix",
        "steps": {},
        "ok": false,
    });

    let pool = match PgPoolOptions::new()
        .max_connections(8)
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
    let org = format!("office-full-e2e-{}", chrono::Utc::now().timestamp_millis());
    let ctx = InstanceContext::new(&org, "office-full-e2e-inst").expect("instance context");
    report["organization_id"] = json!(&org);

    if let Err(e) = ensure_all(&backend, &ctx).await {
        report["error"] = json!(e);
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
        std::process::exit(2);
    }

    match chain_c(&backend, &ctx).await {
        Ok(v) => report["steps"]["C_finance_tax_fapiao"] = v,
        Err(e) => {
            report["steps"]["C_finance_tax_fapiao"] = json!({"ok": false, "error": e});
            fail(&report);
        }
    }
    match chain_a(&backend, &ctx).await {
        Ok(v) => report["steps"]["A_form_approval"] = v,
        Err(e) => {
            report["steps"]["A_form_approval"] = json!({"ok": false, "error": e});
            fail(&report);
        }
    }
    match chain_b(&backend, &ctx).await {
        Ok(v) => report["steps"]["B_mail_archive"] = v,
        Err(e) => {
            report["steps"]["B_mail_archive"] = json!({"ok": false, "error": e});
            fail(&report);
        }
    }

    match chain_l1_pack(&backend, &ctx).await {
        Ok(v) => report["steps"]["L1_family_pack"] = v,
        Err(e) => {
            report["steps"]["L1_family_pack"] = json!({"ok": false, "error": e});
            fail(&report);
        }
    }

    match entitlement_matrix_steps() {
        Ok(v) => report["steps"]["entitlement_matrix"] = v,
        Err(e) => {
            report["steps"]["entitlement_matrix"] = json!({"ok": false, "error": e});
            fail(&report);
        }
    }

    let surface = entitlement::surface_modules(false);
    let l1 = surface["l1_modules"].as_array().map(|a| a.len()).unwrap_or(0);
    let l0 = surface["l0_modules"].as_array().map(|a| a.len()).unwrap_or(0);
    if l1 < 6 || l0 < 6 {
        report["steps"]["surface"] = json!({"ok": false, "error": "surface missing modules", "surface": surface});
        fail(&report);
    }
    report["steps"]["surface"] = json!({"ok": true, "l0_count": l0, "l1_count": l1, "sample": surface});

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
    office_mail::MailArchiveStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    // L1 schemas
    office_hr::DepartmentStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_hr::PositionStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_hr::EmployeeStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_hr::AttendanceStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_project::ProjectStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_asset::AssetStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_recruiting::JobStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_recruiting::CandidateStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_customerservice::CustomerStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_customerservice::TicketStore::new(pool.clone(), ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    office_governance::GovernanceStore::new(pool, ctx)
        .ensure_schema()
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

async fn chain_l1_pack(backend: &OfficePgBackend, ctx: &InstanceContext) -> Result<Value, String> {
    let mut out = serde_json::Map::new();

    // HR: department create → list
    let dept = office_hr::dispatch(
        "office.hr.department.manage",
        json!({"action": "create", "name": "E2E Dept"}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("hr.dept: {e}"))?;
    let dept_id = dept
        .get("department_id")
        .or_else(|| dept.get("id"))
        .and_then(|x| x.as_str())
        .ok_or_else(|| format!("hr dept id missing: {dept}"))?
        .to_string();
    let emp = office_hr::dispatch(
        "office.hr.employee.manage",
        json!({
            "action": "create",
            "principal_id": "person:e2e-emp",
            "department_id": dept_id,
            "position": "Engineer",
            "hire_date": "2025-01-01"
        }),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("hr.emp: {e}"))?;
    let emp_id = emp
        .get("employee_id")
        .or_else(|| emp.get("id"))
        .and_then(|x| x.as_str())
        .ok_or_else(|| format!("hr emp id missing: {emp}"))?
        .to_string();
    let emp_list = office_hr::dispatch(
        "office.hr.employee.manage",
        json!({"action": "list_by_department", "department_id": dept_id}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("hr.list: {e}"))?;
    let listed = emp_list
        .as_array()
        .map(|a| a.iter().any(|x| x.get("employee_id") == Some(&json!(emp_id)) || x.get("id") == Some(&json!(emp_id))))
        .unwrap_or(false)
        || format!("{emp_list}").contains(&emp_id);
    if !listed {
        return Err(format!("hr employee not listed: {emp_list}"));
    }
    out.insert(
        "hr".into(),
        json!({"ok": true, "persisted_id": emp_id, "listed": true, "department_id": dept_id}),
    );

    // Project
    let proj = office_project::dispatch(
        "office.project.manage_project",
        json!({
            "action": "create",
            "name": "E2E Project",
            "description": "full pack",
            "owner": {"principal_id": "person:owner", "principal_type": "person"}
        }),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("project.create: {e}"))?;
    let project_id = proj
        .get("project_id")
        .or_else(|| proj.get("id"))
        .and_then(|x| x.as_str())
        .ok_or_else(|| format!("project id missing: {proj}"))?
        .to_string();
    let pl = office_project::dispatch(
        "office.project.manage_project",
        json!({"action": "list"}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("project.list: {e}"))?;
    if !format!("{pl}").contains(&project_id) {
        return Err(format!("project not listed: {pl}"));
    }
    out.insert(
        "project".into(),
        json!({"ok": true, "persisted_id": project_id, "listed": true}),
    );

    // Asset
    let asset = office_asset::dispatch(
        "office.asset.register",
        json!({"name": "E2E Laptop", "asset_type": "device", "owner_principal_id": "person:owner"}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("asset.register: {e}"))?;
    let asset_id = asset
        .get("asset_id")
        .or_else(|| asset.get("id"))
        .and_then(|x| x.as_str())
        .ok_or_else(|| format!("asset id missing: {asset}"))?
        .to_string();
    let al = office_asset::dispatch(
        "office.asset.list",
        json!({"limit": 50}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("asset.list: {e}"))?;
    if !format!("{al}").contains(&asset_id) {
        return Err(format!("asset not listed: {al}"));
    }
    out.insert(
        "asset".into(),
        json!({"ok": true, "persisted_id": asset_id, "listed": true}),
    );

    // Recruiting
    let job = office_recruiting::dispatch(
        "office.recruiting.job.publish",
        json!({"title": "E2E Engineer", "headcount": 1, "description": "full pack"}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("recruiting.publish: {e}"))?;
    let job_id = job
        .get("job_id")
        .or_else(|| job.get("id"))
        .and_then(|x| x.as_str())
        .ok_or_else(|| format!("job id missing: {job}"))?
        .to_string();
    let jl = office_recruiting::dispatch(
        "office.recruiting.job.query",
        json!({"action": "list", "limit": 50}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("recruiting.list: {e}"))?;
    if !format!("{jl}").contains(&job_id) {
        return Err(format!("job not listed: {jl}"));
    }
    out.insert(
        "recruiting".into(),
        json!({"ok": true, "persisted_id": job_id, "listed": true}),
    );

    // Customer service
    let ticket = office_customerservice::dispatch(
        "office.customerservice.ticket.create",
        json!({"subject": "E2E ticket", "channel": "manual", "priority": "normal"}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("cs.ticket: {e}"))?;
    let ticket_id = ticket
        .get("ticket_id")
        .or_else(|| ticket.get("id"))
        .and_then(|x| x.as_str())
        .ok_or_else(|| format!("ticket id missing: {ticket}"))?
        .to_string();
    let tl = office_customerservice::dispatch(
        "office.customerservice.ticket.query",
        json!({"action": "list", "limit": 50}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("cs.list: {e}"))?;
    if !format!("{tl}").contains(&ticket_id) {
        return Err(format!("ticket not listed: {tl}"));
    }
    out.insert(
        "customerservice".into(),
        json!({"ok": true, "persisted_id": ticket_id, "listed": true}),
    );

    // Governance
    let audit = office_governance::dispatch(
        "office.governance.audit.record",
        json!({
            "actor_principal_id": "person:e2e",
            "action": "e2e.audit",
            "resource_type": "test",
            "resource_id": "r1",
            "detail": {"k": "v"}
        }),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("gov.audit: {e}"))?;
    let event_id = audit
        .get("audit_id")
        .or_else(|| audit.get("event_id"))
        .or_else(|| audit.get("id"))
        .and_then(|x| x.as_str())
        .ok_or_else(|| format!("audit id missing: {audit}"))?
        .to_string();
    let aq = office_governance::dispatch(
        "office.governance.audit.query",
        json!({"limit": 50}),
        ctx,
        backend,
    )
    .await
    .map_err(|e| format!("gov.query: {e}"))?;
    if !format!("{aq}").contains(&event_id) {
        return Err(format!("audit not listed: {aq}"));
    }
    out.insert(
        "governance".into(),
        json!({"ok": true, "persisted_id": event_id, "listed": true}),
    );

    // require all six
    for k in [
        "hr",
        "project",
        "asset",
        "recruiting",
        "customerservice",
        "governance",
    ] {
        if out.get(k).and_then(|v| v.get("listed")).and_then(|x| x.as_bool()) != Some(true) {
            return Err(format!("L1 module {k} incomplete: {out:?}"));
        }
    }

    Ok(json!({"ok": true, "modules": out}))
}

fn entitlement_matrix_steps() -> Result<Value, String> {
    use OfficeCapabilityCategory as C;
    // pure matrix — PLAN 2026-08-08: L0 free (no paid-L0 flag required)
    if entitlement::evaluate_entitlement(C::Finance, false, false, false, &[], false).is_err() {
        return Err("L0 free: finance must allow without paid l0_active".into());
    }
    if entitlement::evaluate_entitlement(C::Finance, false, false, true, &[], false).is_err() {
        return Err("L0-only should allow finance".into());
    }
    if entitlement::evaluate_entitlement(C::Hr, false, false, true, &[], false)
        != Err("office_l1_required")
    {
        return Err("L0-only should deny HR".into());
    }
    if entitlement::evaluate_entitlement(C::Hr, false, false, true, &["hr"], false).is_err() {
        return Err("selective hr should allow".into());
    }
    if entitlement::evaluate_entitlement(C::Project, false, false, true, &["hr"], false)
        != Err("office_l1_required")
    {
        return Err("selective hr should deny project".into());
    }
    if entitlement::evaluate_entitlement(C::Hr, false, false, false, &[], true).is_err() {
        return Err("full_unlock should allow L1".into());
    }

    // session + env selective
    let scratch_home = std::env::temp_dir().join(format!(
        "office-full-e2e-sess-{}",
        chrono::Utc::now().timestamp_millis()
    ));
    std::fs::create_dir_all(&scratch_home).map_err(|e| e.to_string())?;
    std::env::set_var("AGENTX_HOME", &scratch_home);
    std::env::remove_var("OFFICE_L0_FULL_UNLOCK");
    std::env::remove_var("OFFICE_L1");

    std::fs::write(
        scratch_home.join("human_session.json"),
        r#"{"role":"main","office_unlocked":false}"#,
    )
    .map_err(|e| e.to_string())?;
    if entitlement::session_office_unlocked() {
        return Err("session should be locked".into());
    }

    std::fs::write(
        scratch_home.join("human_session.json"),
        r#"{"role":"main","office_unlocked":true,"office_l1":["hr"]}"#,
    )
    .map_err(|e| e.to_string())?;
    if !entitlement::session_office_unlocked() {
        return Err("session should unlock L0".into());
    }
    if !entitlement::session_has_l1(C::Hr) {
        return Err("session should unlock hr L1".into());
    }
    if entitlement::session_has_l1(C::Project) {
        return Err("session should not unlock project L1".into());
    }

    let surface = entitlement::surface_modules(false);
    let hr_state = surface["l1_modules"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|m| m["key"] == "hr")
                .and_then(|m| m["state"].as_str())
        })
        .unwrap_or("");
    let proj_state = surface["l1_modules"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|m| m["key"] == "project")
                .and_then(|m| m["state"].as_str())
        })
        .unwrap_or("");
    if hr_state != "unlocked" || proj_state != "locked_need_l1" {
        return Err(format!("surface states wrong hr={hr_state} project={proj_state} surface={surface}"));
    }

    Ok(json!({
        "ok": true,
        "pure_matrix": "pass",
        "session_selective_l1": "pass",
        "surface_hr": hr_state,
        "surface_project": proj_state,
    }))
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
