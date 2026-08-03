//! AGPK lifecycle engine: plan / install / upgrade / remove / list / show / verify.

use super::approval::{unsigned_security_prompt, ApprovalRequest, Approver};
use super::catalog::{
    apply_agentx_sources_env, catalog_package_from_share, find_in_catalogs, find_share_source,
    load_catalogs, materialize_package_dir, parse_source_ref, SourceRef,
};
use super::gate::{verify_fingerprint, GateStore};
use super::host::AhcpHostRegistry;
use super::pack::{load_manifest, validate_package_dir};
use super::preinstall::discover_preinstalls;
use super::store::AgpkStore;
use super::types::{
    AgpkError, AgpkErrorCode, AgpkManifest, AgpkReceipt, ApprovalInput, InstalledPackage,
    PlanItem,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, serde::Serialize)]
pub struct LifecycleResult {
    pub ok: bool,
    pub receipt: AgpkReceipt,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<InstalledPackage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<serde_json::Value>,
}

#[derive(Debug, Clone)]
pub struct AgpkService {
    pub store: AgpkStore,
    pub host: AhcpHostRegistry,
    pub approver: Approver,
}

impl Default for AgpkService {
    fn default() -> Self {
        Self::from_env()
    }
}

impl AgpkService {
    pub fn from_env() -> Self {
        // 出厂 sources.env → process env（缺键才写；与 list-options / plan 同一发现真源）
        apply_agentx_sources_env();
        let store = AgpkStore::from_env();
        let host = AhcpHostRegistry::new(store.clone());
        Self {
            store,
            host,
            approver: Approver {
                allow_interactive_local: std::env::var("AGPK_ALLOW_LOCAL_PROMPT")
                    .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                    .unwrap_or(false),
            },
        }
    }

    pub fn with_store(store: AgpkStore) -> Self {
        let host = AhcpHostRegistry::new(store.clone());
        Self {
            store,
            host,
            approver: Approver {
                allow_interactive_local: false,
            },
        }
    }

    pub fn list(&self) -> Result<Vec<InstalledPackage>, AgpkError> {
        let mut pkgs = self.store.list()?;
        // Merge preinstall discovery (do not overwrite agent_package installs of same id).
        for pre in discover_preinstalls() {
            if !pkgs.iter().any(|p| p.package_id == pre.package_id) {
                pkgs.push(pre.into());
            }
        }
        Ok(pkgs)
    }

    pub fn show(&self, id: &str) -> Result<InstalledPackage, AgpkError> {
        if let Some(p) = self.store.get(id)? {
            return Ok(p);
        }
        if let Some(pre) = discover_preinstalls()
            .into_iter()
            .find(|e| e.package_id == id || e.name == id)
        {
            return Ok(pre.into());
        }
        // Catalog / share live metadata (not installed) — SPEC 4.1 show
        let catalogs = load_catalogs(self.store.root());
        if let Some((_cat, pkg)) = find_in_catalogs(&catalogs, id, None) {
            return Ok(InstalledPackage {
                package_id: pkg.package_id.clone(),
                name: pkg.name.clone(),
                version: pkg.version.clone(),
                source: "agent_package".into(),
                ahcp_signed: pkg.ahcp_signed,
                install_path: None,
                surface_path: None,
                commands_path: None,
                installed_at: String::new(),
                replaceable: true,
                immutable: false,
            });
        }
        if let Some(src) = find_share_source(id, None)? {
            return Ok(InstalledPackage {
                package_id: src.package_id,
                name: src.name,
                version: src.version,
                source: "agent_package".into(),
                ahcp_signed: src.ahcp_signed,
                install_path: None,
                surface_path: None,
                commands_path: None,
                installed_at: String::new(),
                replaceable: true,
                immutable: false,
            });
        }
        Err(AgpkError::new(
            AgpkErrorCode::NotFound,
            format!("package not found (installed/preinstall/catalog/share): {id}"),
        ))
    }

    pub fn plan(&self, path: &Path) -> Result<PlanItem, AgpkError> {
        let report = validate_package_dir(path)?;
        if !report.ok {
            return Err(AgpkError::new(
                AgpkErrorCode::InvalidPackage,
                report.errors.join("; "),
            ));
        }
        let m = load_manifest(path)?;
        let unsigned = !m.ahcp.signed;
        Ok(PlanItem {
            package_id: m.id.clone(),
            name: m.name.clone(),
            version: m.version.clone(),
            source: m.source().as_str().to_string(),
            ahcp_signed: m.ahcp.signed,
            requires_approval: true,
            requires_unsigned_ack: unsigned,
            security_prompt: if unsigned {
                Some(unsigned_security_prompt(&m.id, &m.name))
            } else {
                None
            },
            actions: vec!["validate".into(), "copy_payload".into(), "register_surface_if_any".into()],
        })
    }

    /// Resolve path / catalog / package_id@ver to a local package directory.
    pub fn resolve_to_path(&self, source: &str) -> Result<PathBuf, AgpkError> {
        self.store.ensure_layout()?;
        let catalogs = load_catalogs(self.store.root());
        let refer = parse_source_ref(source);
        // Only block true preinstall refs / discovered preinstall rows — NOT all
        // package_id prefixes under org.agentnet.agentos-x (share market packages).
        if source.starts_with("preinstall:") {
            return Err(AgpkError::new(
                AgpkErrorCode::SourceUnsupported,
                "cannot install preinstall: ref via package path; use replace flow",
            ));
        }
        if let SourceRef::Catalog {
            package_id,
            ..
        } = &refer
        {
            if discover_preinstalls()
                .iter()
                .any(|p| p.package_id == *package_id || p.name == *package_id)
            {
                return Err(AgpkError::new(
                    AgpkErrorCode::SourceUnsupported,
                    format!(
                        "preinstall entry `{package_id}` is not installed via agent_package path; use replace flow"
                    ),
                ));
            }
        }
        materialize_package_dir(self.store.root(), &catalogs, &refer)
    }

    pub fn plan_ref(&self, source: &str) -> Result<PlanItem, AgpkError> {
        // Prefer discovery metadata (no download) so list-options-visible packages always plan.
        if let Some(item) = self.plan_from_discovery(source)? {
            return Ok(item);
        }
        let path = self.resolve_to_path(source)?;
        self.plan(&path)
    }

    /// Build PlanItem from local catalogs or share live index without downloading artifacts.
    fn plan_from_discovery(&self, source: &str) -> Result<Option<PlanItem>, AgpkError> {
        let refer = parse_source_ref(source);
        match refer {
            SourceRef::Path(_) => Ok(None),
            SourceRef::Catalog {
                catalog_id: _,
                package_id,
                version,
            } => {
                let catalogs = load_catalogs(self.store.root());
                if let Some((_cat, pkg)) =
                    find_in_catalogs(&catalogs, &package_id, version.as_deref())
                {
                    return Ok(Some(plan_item_from_catalog_pkg(pkg)));
                }
                if let Some(src) = find_share_source(&package_id, version.as_deref())? {
                    return Ok(Some(plan_item_from_share(&src)));
                }
                Ok(None)
            }
            SourceRef::Share {
                registration_id,
                version,
            } => {
                let src = find_share_source(&registration_id, version.as_deref())?
                    .ok_or_else(|| {
                        AgpkError::new(
                            AgpkErrorCode::NotFound,
                            format!("share source not found: {registration_id}"),
                        )
                    })?;
                Ok(Some(plan_item_from_share(&src)))
            }
        }
    }

    pub fn install(
        &self,
        path: &Path,
        approval: &ApprovalInput,
    ) -> Result<LifecycleResult, AgpkError> {
        self.install_inner(path, approval, None)
    }

    /// Install from source_ref / path string (Spec §10.2).
    pub fn install_ref(
        &self,
        source: &str,
        approval: &ApprovalInput,
    ) -> Result<LifecycleResult, AgpkError> {
        if let Some(gate_id) = &approval.gate_id {
            let gs = GateStore::from_agpk_root(self.store.root());
            let gate = gs.load(gate_id)?;
            verify_fingerprint(&gate, approval.options_fingerprint.as_deref())?;
            if gate.state != super::types::GateState::Approved
                && !(approval.session_approved && approval.confirmed)
            {
                // allow session_approved path to proceed after apply_choice marked Approved
                if gate.state != super::types::GateState::Approved {
                    return Ok(self.fail_receipt_msg(
                        "install",
                        "pending",
                        "0",
                        false,
                        approval,
                        &AgpkError::new(
                            AgpkErrorCode::ApprovalRequired,
                            format!("gate not approved: {:?}", gate.state),
                        ),
                    ));
                }
            }
        }
        let path = self.resolve_to_path(source)?;
        self.install_inner(&path, approval, Some(source))
    }

    fn install_inner(
        &self,
        path: &Path,
        approval: &ApprovalInput,
        source_ref: Option<&str>,
    ) -> Result<LifecycleResult, AgpkError> {
        // 访客不可装包（主账号会话 · kent 真源）；AGENTX_HOME 默认 store 上级或 env
        let home = std::env::var("AGENTX_HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| self.store.root().parent().unwrap_or(self.store.root()).to_path_buf());
        if let Ok(sess) = crate::human_session::load_session_with_im_fallback(&home) {
            if sess.role != crate::human_session::SessionRole::Main {
                return Err(AgpkError::new(
                    AgpkErrorCode::ApprovalRequired,
                    "agpk install requires main account session (sign in via Talk or `agentx login`); guest cannot install packages",
                ));
            }
        }
        let plan = self.plan(path)?;
        let m = load_manifest(path)?;
        let req = ApprovalRequest {
            op: "install".into(),
            package_id: m.id.clone(),
            package_name: m.name.clone(),
            version: m.version.clone(),
            ahcp_signed: m.ahcp.signed,
            options_summary: format!("install {} {}", m.name, m.version),
        };
        let approved = match self.approver.resolve(&req, approval) {
            Ok(a) => a,
            Err(e) => {
                return Ok(self.fail_receipt("install", &m, approval, &e));
            }
        };
        let _ = source_ref;

        let install_root = self.store.packages_dir().join(&m.id);
        if install_root.exists() {
            // upgrade path when already present
            let _ = fs::remove_dir_all(&install_root);
        }
        fs::create_dir_all(&install_root).map_err(|e| {
            AgpkError::new(AgpkErrorCode::Io, format!("mkdir install root: {e}"))
        })?;

        // Copy package tree for audit + run INSTALL
        let staging = self.store.packages_dir().join(format!(".staging-{}", m.id));
        let _ = fs::remove_dir_all(&staging);
        copy_dir_all(path, &staging)?;
        run_install_script(&staging, &install_root, &m)?;

        // A0 C1–C2: command face is mandatory for agent_package — write system registry
        let commands_src = if path.join("agent-commands.json").is_file() {
            path.join("agent-commands.json")
        } else if staging.join("agent-commands.json").is_file() {
            staging.join("agent-commands.json")
        } else if install_root.join("agent-commands.json").is_file() {
            install_root.join("agent-commands.json")
        } else {
            // cleanup partial install
            let _ = fs::remove_dir_all(&install_root);
            let _ = fs::remove_dir_all(&staging);
            return Err(AgpkError::new(
                AgpkErrorCode::InvalidPackage,
                "agent-commands.json required: package must expose agent command face before install can complete",
            ));
        };
        let usage_src = [
            "AGENT_CAPABILITIES.md",
            "USAGE.md",
            "USAGE.txt",
            "docs/USAGE.md",
            "docs/AGENT_CAPABILITIES.md",
        ]
        .iter()
        .map(|n| path.join(n))
        .find(|p| p.is_file())
        .or_else(|| {
            [
                "AGENT_CAPABILITIES.md",
                "USAGE.md",
                "USAGE.txt",
            ]
            .iter()
            .map(|n| staging.join(n))
            .find(|p| p.is_file())
        });
        if usage_src.is_none() {
            let _ = fs::remove_dir_all(&install_root);
            let _ = fs::remove_dir_all(&staging);
            return Err(AgpkError::new(
                AgpkErrorCode::InvalidPackage,
                "usage guidance required (AGENT_CAPABILITIES.md or USAGE.md)",
            ));
        }
        // drop previous command face if reinstall
        let _ = self.host.unregister_commands(&m.id);
        // Prefer short USAGE.md for local registry when both exist (C1 brief + market longform pointers).
        let usage_src = {
            let prefer = ["USAGE.md", "AGENT_CAPABILITIES.md", "USAGE.txt"];
            prefer
                .iter()
                .map(|n| path.join(n))
                .find(|p| p.is_file())
                .or(usage_src)
        };
        let cmd_reg = match self.host.register_commands_with_docs(
            &m.id,
            &m.version,
            &commands_src,
            usage_src.as_deref(),
            m.docs.clone(),
        ) {
            Ok(r) => r,
            Err(e) => {
                let _ = fs::remove_dir_all(&install_root);
                let _ = fs::remove_dir_all(&staging);
                return Err(e);
            }
        };
        // also copy command face into install root for package-local audit
        let _ = fs::copy(&commands_src, install_root.join("agent-commands.json"));

        let mut surface_path = None;
        if let Some(rel) = &m.ahcp.surface {
            let src = path.join(rel);
            if src.is_file() {
                match self.host.register(&m.id, &src, m.ahcp.badge.clone()) {
                    Ok(reg) => surface_path = Some(reg.surface_path),
                    Err(e) => {
                        // Non-fatal for unsigned partial; fatal for full claims already validated
                        tracing::warn!("AHCP surface register failed: {e}");
                    }
                }
            }
        }

        let installed = InstalledPackage {
            package_id: m.id.clone(),
            name: m.name.clone(),
            version: m.version.clone(),
            source: m.source().as_str().to_string(),
            ahcp_signed: m.ahcp.signed,
            install_path: Some(install_root.clone()),
            surface_path,
            commands_path: Some(cmd_reg.commands_path.clone()),
            installed_at: chrono::Utc::now().to_rfc3339(),
            replaceable: true,
            immutable: false,
        };
        self.store.upsert(installed.clone())?;
        let _ = fs::remove_dir_all(&staging);

        // FreeDesktop refresh if package shipped .desktop (best-effort · SPEC 4.4)
        let _ = Command::new("update-desktop-database")
            .arg(format!(
                "{}/.local/share/applications",
                std::env::var("HOME").unwrap_or_default()
            ))
            .status();
        let _ = Command::new("update-desktop-database")
            .arg("/usr/share/applications")
            .status();

        let mut approval_rec = approved.to_record();
        approval_rec.gate_id = approval.gate_id.clone();
        approval_rec.options_fingerprint = approval.options_fingerprint.clone();
        let receipt = AgpkReceipt {
            receipt_id: new_receipt_id(),
            op: "install".into(),
            package_id: m.id.clone(),
            version: m.version.clone(),
            source: m.source().as_str().to_string(),
            ahcp_signed: m.ahcp.signed,
            approval: approval_rec,
            at: chrono::Utc::now().to_rfc3339(),
            actor: approval.actor.clone(),
            ok: true,
            error: None,
            installed_path: Some(install_root),
        };
        self.store.write_receipt(&receipt)?;
        let _ = plan; // plan already enforced via validate
        Ok(LifecycleResult {
            ok: true,
            receipt,
            package: Some(installed),
            error: None,
        })
    }

    pub fn upgrade(
        &self,
        path: &Path,
        approval: &ApprovalInput,
    ) -> Result<LifecycleResult, AgpkError> {
        // Same as install (replace).
        self.install(path, approval).map(|mut r| {
            r.receipt.op = "upgrade".into();
            r
        })
    }

    pub fn remove(
        &self,
        id: &str,
        approval: &ApprovalInput,
    ) -> Result<LifecycleResult, AgpkError> {
        // Preinstall: never removed via agent_package path (immutable or bake-time)
        if let Some(pre) = discover_preinstalls()
            .into_iter()
            .find(|e| e.package_id == id || e.name == id)
        {
            let err = if pre.immutable {
                AgpkError::new(
                    AgpkErrorCode::PreinstallImmutable,
                    format!("cannot remove immutable preinstall: {id}"),
                )
            } else {
                AgpkError::new(
                    AgpkErrorCode::SourceUnsupported,
                    format!(
                        "preinstall `{id}` is image-baked; not removed via agpk remove (use replace flow)"
                    ),
                )
            };
            return Ok(LifecycleResult {
                ok: false,
                receipt: AgpkReceipt {
                    receipt_id: new_receipt_id(),
                    op: "remove".into(),
                    package_id: id.into(),
                    version: pre.version,
                    source: "preinstall".into(),
                    ahcp_signed: true,
                    approval: super::types::ApprovalRecord {
                        channel: "none".into(),
                        confirmed: false,
                        ack_unsigned: false,
                        actor: approval.actor.clone(),
                        note: None,
                        gate_id: approval.gate_id.clone(),
                        options_fingerprint: approval.options_fingerprint.clone(),
                    },
                    at: chrono::Utc::now().to_rfc3339(),
                    actor: approval.actor.clone(),
                    ok: false,
                    error: Some(err.code().as_str().into()),
                    installed_path: None,
                },
                package: None,
                error: Some(err.to_json()),
            });
        }

        let existing = self.store.get(id)?.ok_or_else(|| {
            AgpkError::new(AgpkErrorCode::NotFound, format!("not installed: {id}"))
        })?;

        let req = ApprovalRequest {
            op: "remove".into(),
            package_id: existing.package_id.clone(),
            package_name: existing.name.clone(),
            version: existing.version.clone(),
            ahcp_signed: existing.ahcp_signed,
            options_summary: format!("remove {}", existing.package_id),
        };
        let approved = match self.approver.resolve(&req, approval) {
            Ok(a) => a,
            Err(e) => {
                return Ok(LifecycleResult {
                    ok: false,
                    receipt: AgpkReceipt {
                        receipt_id: new_receipt_id(),
                        op: "remove".into(),
                        package_id: existing.package_id.clone(),
                        version: existing.version.clone(),
                        source: existing.source.clone(),
                        ahcp_signed: existing.ahcp_signed,
                        approval: super::types::ApprovalRecord {
                            channel: "none".into(),
                            confirmed: false,
                            ack_unsigned: false,
                            actor: approval.actor.clone(),
                            note: None,
                            gate_id: approval.gate_id.clone(),
                            options_fingerprint: approval.options_fingerprint.clone(),
                        },
                        at: chrono::Utc::now().to_rfc3339(),
                        actor: approval.actor.clone(),
                        ok: false,
                        error: Some(e.code().as_str().into()),
                        installed_path: existing.install_path.clone(),
                    },
                    package: None,
                    error: Some(e.to_json()),
                });
            }
        };

        if let Some(path) = &existing.install_path {
            let _ = fs::remove_dir_all(path);
        }
        let _ = self.host.unregister(&existing.package_id);
        let _ = self.host.unregister_commands(&existing.package_id);
        self.store.remove(&existing.package_id)?;

        let receipt = AgpkReceipt {
            receipt_id: new_receipt_id(),
            op: "remove".into(),
            package_id: existing.package_id.clone(),
            version: existing.version.clone(),
            source: existing.source.clone(),
            ahcp_signed: existing.ahcp_signed,
            approval: approved.to_record(),
            at: chrono::Utc::now().to_rfc3339(),
            actor: approval.actor.clone(),
            ok: true,
            error: None,
            installed_path: existing.install_path.clone(),
        };
        self.store.write_receipt(&receipt)?;
        Ok(LifecycleResult {
            ok: true,
            receipt,
            package: None,
            error: None,
        })
    }

    pub fn verify(&self, id_or_path: &str) -> Result<serde_json::Value, AgpkError> {
        let path = Path::new(id_or_path);
        if path.is_dir() {
            let report = validate_package_dir(path)?;
            return Ok(serde_json::to_value(report).unwrap());
        }
        let pkg = self.show(id_or_path)?;
        let mut checks = vec![serde_json::json!({
            "check": "registry",
            "ok": true,
            "package_id": pkg.package_id,
            "version": pkg.version,
            "source": pkg.source,
            "ahcp_signed": pkg.ahcp_signed,
        })];
        if let Some(p) = &pkg.install_path {
            checks.push(serde_json::json!({
                "check": "install_path_exists",
                "ok": p.exists(),
                "path": p,
            }));
        }
        if let Some(s) = &pkg.surface_path {
            checks.push(serde_json::json!({
                "check": "surface_registered",
                "ok": s.exists(),
                "path": s,
            }));
        }
        Ok(serde_json::json!({
            "ok": checks.iter().all(|c| c["ok"] == true),
            "package": pkg,
            "checks": checks,
        }))
    }

    pub fn search(&self, query: &str) -> Result<Vec<InstalledPackage>, AgpkError> {
        let q = query.to_ascii_lowercase();
        Ok(self
            .list()?
            .into_iter()
            .filter(|p| {
                p.package_id.to_ascii_lowercase().contains(&q)
                    || p.name.to_ascii_lowercase().contains(&q)
            })
            .collect())
    }

    /// First-class agent discovery of installed package command faces (A0 C3).
    pub fn list_commands(
        &self,
        package_id: Option<&str>,
    ) -> Result<Vec<crate::agpk::types::AgpkCommandEntry>, AgpkError> {
        self.host.list_commands(package_id)
    }

    /// List command-face registrations in the system registry.
    pub fn list_command_faces(
        &self,
    ) -> Result<Vec<crate::agpk::types::CommandFaceRegistration>, AgpkError> {
        self.host.list_command_faces()
    }

    /// First-class agent invoke of a registered command (A0 C4).
    ///
    /// Routes by `driver.kind` in the package's agent-commands.json:
    /// - `process` / `script` / `cli_scripts`: run command `entry` argv under install root
    /// - `agentx_chrome_tools` / `agentx_builtin_family`: resolve engine + return builtin dispatch
    ///   (chrome.* tools are enabled when this package is installed; optional headless probe)
    pub fn invoke(
        &self,
        command_id: &str,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AgpkError> {
        let commands = self.list_commands(None)?;
        let cmd = commands
            .iter()
            .find(|c| {
                c.id == command_id || c.alias.as_deref() == Some(command_id)
            })
            .ok_or_else(|| {
                AgpkError::new(
                    AgpkErrorCode::NotFound,
                    format!("command not registered (install package first): {command_id}"),
                )
            })?
            .clone();

        let pkg = self.show(&cmd.package_id)?;
        let install_root = pkg.install_path.clone().ok_or_else(|| {
            AgpkError::new(
                AgpkErrorCode::NotFound,
                format!("package {} has no install_path", cmd.package_id),
            )
        })?;
        if !install_root.exists() {
            return Err(AgpkError::new(
                AgpkErrorCode::NotFound,
                format!("install path missing: {}", install_root.display()),
            ));
        }

        let doc = self.host.load_commands_doc(&cmd.package_id)?;
        let driver_kind = doc
            .get("driver")
            .and_then(|d| d.get("kind"))
            .and_then(|k| k.as_str())
            .unwrap_or("process")
            .to_string();

        // Per-command entry, else args.entry, else empty
        let mut entry = cmd.entry.clone().unwrap_or_default();
        if entry.is_empty() {
            if let Some(arr) = args.get("entry").and_then(|e| e.as_array()) {
                entry = arr
                    .iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect();
            }
        }

        match driver_kind.as_str() {
            // process-like + IoT/edge bridges (2026-07-28): same spawn path, edge injects AGPK_EDGE_*
            "process"
            | "script"
            | "cli_scripts"
            | "package_declared"
            | "agentx_edge_transport"
            | "edge_device" => {
                if entry.is_empty() {
                    return Err(AgpkError::new(
                        AgpkErrorCode::CommandFailed,
                        format!(
                            "command {command_id} has no entry argv (driver={driver_kind}); declare entry in agent-commands.json"
                        ),
                    ));
                }
                // Resolve first token relative to install root when not absolute
                let mut argv = entry;
                if let Some(bin) = argv.first_mut() {
                    let p = std::path::Path::new(bin.as_str());
                    if p.is_relative() {
                        let cand = install_root.join(&*bin);
                        if cand.exists() {
                            *bin = cand.to_string_lossy().into_owned();
                        }
                    }
                }
                let program = argv[0].clone();
                let rest = &argv[1..];
                let mut cmd_proc = std::process::Command::new(&program);
                cmd_proc.args(rest);
                // Optional extra argv from invoke args: { "argv": ["..."] } or { "args": ["..."] }
                if let Some(extra) = args
                    .get("argv")
                    .or_else(|| args.get("args"))
                    .and_then(|e| e.as_array())
                {
                    for x in extra {
                        if let Some(s) = x.as_str() {
                            cmd_proc.arg(s);
                        }
                    }
                } else if let Some(path) = args.get("path").and_then(|p| p.as_str()) {
                    // convenience for validate/scaffold style tools
                    cmd_proc.arg(path);
                }
                cmd_proc.current_dir(&install_root);
                cmd_proc.env("AGPK_PACKAGE_ID", &cmd.package_id);
                cmd_proc.env("AGPK_INSTALL_ROOT", install_root.as_os_str());
                cmd_proc.env("AGPK_COMMAND_ID", command_id);
                let edge_op = normalize_edge_op(command_id);
                if matches!(
                    driver_kind.as_str(),
                    "agentx_edge_transport" | "edge_device"
                ) {
                    cmd_proc.env("AGPK_EDGE_OP", &edge_op);
                    cmd_proc.env(
                        "AGPK_INVOKE_ARGS_JSON",
                        args.to_string().chars().take(64 * 1024).collect::<String>(),
                    );
                }
                // optional env from args.env object
                if let Some(env_map) = args.get("env").and_then(|e| e.as_object()) {
                    for (k, v) in env_map {
                        if let Some(s) = v.as_str() {
                            cmd_proc.env(k, s);
                        }
                    }
                }
                let output = cmd_proc.output().map_err(|e| {
                    AgpkError::new(
                        AgpkErrorCode::CommandFailed,
                        format!("spawn {program}: {e}"),
                    )
                })?;
                let stdout = String::from_utf8_lossy(&output.stdout).to_string();
                let stderr = String::from_utf8_lossy(&output.stderr).to_string();
                let code = output.status.code();
                if !output.status.success() {
                    return Err(AgpkError::new(
                        AgpkErrorCode::CommandFailed,
                        format!(
                            "command {command_id} exit={code:?}: {}",
                            stderr.chars().take(500).collect::<String>()
                        ),
                    ));
                }
                let mut result = serde_json::json!({
                    "ok": true,
                    "command_id": command_id,
                    "package_id": cmd.package_id,
                    "driver": driver_kind,
                    "exit_code": code,
                    "stdout": stdout,
                    "stderr": stderr,
                    "presentation": "projection.* for human view if needed",
                });
                if matches!(
                    driver_kind.as_str(),
                    "agentx_edge_transport" | "edge_device"
                ) {
                    result["edge_op"] = serde_json::json!(edge_op);
                }
                Ok(result)
            }
            "agentx_chrome_tools" | "agentx_builtin_family" => {
                let engine = resolve_browser_engine(&self.store, &cmd.package_id, &install_root)
                    .ok_or_else(|| {
                        AgpkError::new(
                            AgpkErrorCode::CommandFailed,
                            format!(
                                "no headless engine found for {} (AGENTX_BROWSER_BINARY / install tree)",
                                cmd.package_id
                            ),
                        )
                    })?;
                invoke_chrome_engine(&engine, command_id, args, &install_root).map(|mut v| {
                    v["package_id"] = serde_json::json!(cmd.package_id);
                    v["driver"] = serde_json::json!(driver_kind);
                    v
                })
            }
            other => Err(AgpkError::new(
                AgpkErrorCode::CommandFailed,
                format!("unsupported driver.kind={other} for {command_id}"),
            )),
        }
    }

    fn fail_receipt(
        &self,
        op: &str,
        m: &AgpkManifest,
        approval: &ApprovalInput,
        err: &AgpkError,
    ) -> LifecycleResult {
        self.fail_receipt_msg(
            op,
            &m.id,
            &m.version,
            m.ahcp.signed,
            approval,
            err,
        )
    }

    fn fail_receipt_msg(
        &self,
        op: &str,
        package_id: &str,
        version: &str,
        ahcp_signed: bool,
        approval: &ApprovalInput,
        err: &AgpkError,
    ) -> LifecycleResult {
        let receipt = AgpkReceipt {
            receipt_id: new_receipt_id(),
            op: op.into(),
            package_id: package_id.into(),
            version: version.into(),
            source: "agent_package".into(),
            ahcp_signed,
            approval: super::types::ApprovalRecord {
                channel: "none".into(),
                confirmed: false,
                ack_unsigned: approval.ack_unsigned,
                actor: approval.actor.clone(),
                note: None,
                gate_id: approval.gate_id.clone(),
                options_fingerprint: approval.options_fingerprint.clone(),
            },
            at: chrono::Utc::now().to_rfc3339(),
            actor: approval.actor.clone(),
            ok: false,
            error: Some(err.code().as_str().into()),
            installed_path: None,
        };
        let _ = self.store.write_receipt(&receipt);
        LifecycleResult {
            ok: false,
            receipt,
            package: None,
            error: Some(err.to_json()),
        }
    }
}

fn plan_item_from_catalog_pkg(pkg: &super::types::CatalogPackage) -> PlanItem {
    let unsigned = !pkg.ahcp_signed;
    PlanItem {
        package_id: pkg.package_id.clone(),
        name: pkg.name.clone(),
        version: pkg.version.clone(),
        source: "agent_package".into(),
        ahcp_signed: pkg.ahcp_signed,
        requires_approval: true,
        requires_unsigned_ack: unsigned,
        security_prompt: if unsigned {
            Some(unsigned_security_prompt(&pkg.package_id, &pkg.name))
        } else {
            None
        },
        actions: vec![
            "validate".into(),
            "download_if_needed".into(),
            "copy_payload".into(),
            "register_surface_if_any".into(),
        ],
    }
}

fn plan_item_from_share(src: &super::catalog::ShareAgpkSource) -> PlanItem {
    let pkg = catalog_package_from_share(src);
    let mut item = plan_item_from_catalog_pkg(&pkg);
    // annotate share registration for clients
    item.actions.insert(0, format!("share:{}", src.registration_id));
    item
}

fn new_receipt_id() -> String {
    format!("agpk-{}", uuid_like())
}

fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{t:x}")
}

/// Map command id → edge operation token for AGPK_EDGE_OP (IoT/edge packages).
fn normalize_edge_op(command_id: &str) -> String {
    let id = command_id.to_ascii_lowercase();
    if id.contains("acl.set") || id.ends_with(".acl_set") || id.contains("acl_set") {
        "acl_set".into()
    } else if id.contains("acl.get") || id.ends_with(".acl_get") || id.contains("acl_get") {
        "acl_get".into()
    } else if id.contains("subscribe") || id.contains("stream") {
        "subscribe".into()
    } else if id.contains("device.list") || id.ends_with(".list") || id.contains(".list") {
        "list".into()
    } else if id.contains("device.write") || id.contains("actuate") || id.contains(".write") {
        "write".into()
    } else if id.contains("device.read") || id.contains("telemetry") || id.contains(".read") {
        "read".into()
    } else {
        "other".into()
    }
}

/// Resolve headless Chromium binary from env, env.d, or install tree.
fn resolve_browser_engine(
    store: &AgpkStore,
    package_id: &str,
    install_root: &Path,
) -> Option<PathBuf> {
    if let Ok(p) = std::env::var("AGENTX_BROWSER_BINARY") {
        let pb = PathBuf::from(&p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    let envd = store
        .root()
        .join("env.d")
        .join(format!("{package_id}.env"));
    if let Ok(raw) = fs::read_to_string(envd) {
        for line in raw.lines() {
            if let Some(rest) = line
                .strip_prefix("export AGENTX_BROWSER_BINARY=")
                .or_else(|| line.strip_prefix("AGENTX_BROWSER_BINARY="))
            {
                let pb = PathBuf::from(rest.trim());
                if pb.is_file() {
                    return Some(pb);
                }
            }
        }
    }
    let probe = install_root.join("agentnet.browser.env");
    if let Ok(raw) = fs::read_to_string(probe) {
        for line in raw.lines() {
            if let Some(rest) = line
                .strip_prefix("export AGENTX_BROWSER_BINARY=")
                .or_else(|| line.strip_prefix("AGENTX_BROWSER_BINARY="))
            {
                let pb = PathBuf::from(rest.trim());
                if pb.is_file() {
                    return Some(pb);
                }
            }
        }
    }
    // Walk install tree for headless_shell / chrome-headless-shell
    fn walk(dir: &Path, depth: u8) -> Option<PathBuf> {
        if depth > 6 {
            return None;
        }
        let rd = fs::read_dir(dir).ok()?;
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_file() {
                let name = p.file_name()?.to_str()?;
                if name == "headless_shell" || name == "chrome-headless-shell" {
                    return Some(p);
                }
            } else if p.is_dir() {
                if let Some(f) = walk(&p, depth + 1) {
                    return Some(f);
                }
            }
        }
        None
    }
    walk(install_root, 0)
}

/// Classify chrome.*/browser.* command into engine action.
fn chrome_action(command_id: &str) -> &'static str {
    let id = command_id.to_ascii_lowercase();
    if id.contains("screenshot") {
        return "screenshot";
    }
    if id.contains("extract")
        || id.contains("read_structure")
        || id.contains("snapshot")
        || id.ends_with(".find")
    {
        return "extract";
    }
    if id.contains("open_url")
        || id.contains("navigate")
        || id.contains("reload")
        || id.contains("nav.")
    {
        return "navigate";
    }
    if id.contains("version") || id.ends_with(".status") {
        return "version";
    }
    // default: treat as navigate when url present, else version
    "navigate"
}

/// Run representative chrome commands against installed headless engine (A0 C4).
fn invoke_chrome_engine(
    engine: &Path,
    command_id: &str,
    args: &serde_json::Value,
    install_root: &Path,
) -> Result<serde_json::Value, AgpkError> {
    let action = chrome_action(command_id);
    let url = args
        .get("url")
        .or_else(|| args.get("uri"))
        .and_then(|v| v.as_str())
        .unwrap_or("https://example.com")
        .to_string();
    let work = install_root.join(".agpk_invoke_work");
    let _ = fs::create_dir_all(&work);
    let ud = work.join("ud");
    let _ = fs::create_dir_all(&ud);

    match action {
        "version" => {
            let output = Command::new(engine)
                .arg("--version")
                .output()
                .map_err(|e| {
                    AgpkError::new(AgpkErrorCode::CommandFailed, format!("engine version: {e}"))
                })?;
            if !output.status.success() {
                return Err(AgpkError::new(
                    AgpkErrorCode::CommandFailed,
                    format!(
                        "engine --version failed: {}",
                        String::from_utf8_lossy(&output.stderr)
                    ),
                ));
            }
            let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
            Ok(serde_json::json!({
                "ok": true,
                "command_id": command_id,
                "action": "version",
                "engine": engine,
                "version": version,
                "presentation": "projection.* for human view if needed",
            }))
        }
        "navigate" | "extract" => {
            let dom_path = work.join("page.dom.html");
            let output = Command::new(engine)
                .args([
                    "--headless=new",
                    "--disable-gpu",
                    "--no-sandbox",
                    "--virtual-time-budget=15000",
                ])
                .arg(format!("--user-data-dir={}", ud.display()))
                .arg("--dump-dom")
                .arg(&url)
                .output()
                .map_err(|e| {
                    AgpkError::new(AgpkErrorCode::CommandFailed, format!("engine dump-dom: {e}"))
                })?;
            let dom = String::from_utf8_lossy(&output.stdout).to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            if dom.trim().is_empty() && !output.status.success() {
                return Err(AgpkError::new(
                    AgpkErrorCode::CommandFailed,
                    format!(
                        "dump-dom empty/failed for {url}: {}",
                        stderr.chars().take(400).collect::<String>()
                    ),
                ));
            }
            let _ = fs::write(&dom_path, &dom);
            // crude title / text extract without full HTML parser
            let title = dom
                .split_once("<title>")
                .and_then(|(_, rest)| rest.split_once("</title>"))
                .map(|(t, _)| t.trim().to_string())
                .unwrap_or_default();
            let text_snip: String = {
                // strip tags roughly for a readable snippet
                let mut out = String::new();
                let mut in_tag = false;
                for ch in dom.chars() {
                    match ch {
                        '<' => in_tag = true,
                        '>' => in_tag = false,
                        _ if !in_tag => out.push(ch),
                        _ => {}
                    }
                    if out.len() > 400 {
                        break;
                    }
                }
                out.split_whitespace().collect::<Vec<_>>().join(" ")
            };
            if action == "navigate" && title.is_empty() && text_snip.is_empty() {
                return Err(AgpkError::new(
                    AgpkErrorCode::CommandFailed,
                    format!("navigate produced empty document for {url}"),
                ));
            }
            Ok(serde_json::json!({
                "ok": true,
                "command_id": command_id,
                "action": action,
                "engine": engine,
                "url": url,
                "title": title,
                "text_snip": text_snip,
                "dom_bytes": dom.len(),
                "dom_path": dom_path,
                "exit_code": output.status.code(),
                "presentation": "projection.* for human view if needed",
            }))
        }
        "screenshot" => {
            let shot = work.join("page.png");
            let _ = fs::remove_file(&shot);
            // Chromium writes screenshot relative to cwd when given --screenshot=path
            let output = Command::new(engine)
                .args([
                    "--headless=new",
                    "--disable-gpu",
                    "--no-sandbox",
                    "--virtual-time-budget=15000",
                ])
                .arg(format!("--user-data-dir={}", ud.display()))
                .arg(format!("--screenshot={}", shot.display()))
                .arg(&url)
                .current_dir(&work)
                .output()
                .map_err(|e| {
                    AgpkError::new(
                        AgpkErrorCode::CommandFailed,
                        format!("engine screenshot: {e}"),
                    )
                })?;
            // Some builds write "screenshot.png" in cwd
            let shot_path = if shot.is_file() {
                shot.clone()
            } else if work.join("screenshot.png").is_file() {
                work.join("screenshot.png")
            } else {
                // search work
                fs::read_dir(&work)
                    .ok()
                    .and_then(|rd| {
                        rd.flatten()
                            .map(|e| e.path())
                            .find(|p| {
                                p.extension()
                                    .and_then(|x| x.to_str())
                                    .map(|x| x.eq_ignore_ascii_case("png"))
                                    .unwrap_or(false)
                            })
                    })
                    .ok_or_else(|| {
                        AgpkError::new(
                            AgpkErrorCode::CommandFailed,
                            format!(
                                "screenshot file missing after engine run (stderr={})",
                                String::from_utf8_lossy(&output.stderr)
                                    .chars()
                                    .take(300)
                                    .collect::<String>()
                            ),
                        )
                    })?
            };
            let bytes = fs::metadata(&shot_path)
                .map(|m| m.len())
                .unwrap_or(0);
            if bytes < 100 {
                return Err(AgpkError::new(
                    AgpkErrorCode::CommandFailed,
                    format!("screenshot too small ({bytes} bytes)"),
                ));
            }
            Ok(serde_json::json!({
                "ok": true,
                "command_id": command_id,
                "action": "screenshot",
                "engine": engine,
                "url": url,
                "screenshot_path": shot_path,
                "screenshot_bytes": bytes,
                "exit_code": output.status.code(),
                "presentation": "projection.* for human view if needed",
            }))
        }
        other => Err(AgpkError::new(
            AgpkErrorCode::CommandFailed,
            format!("unsupported chrome action mapping: {other}"),
        )),
    }
}

fn copy_dir_all(src: &Path, dst: &Path) -> Result<(), AgpkError> {
    fs::create_dir_all(dst)
        .map_err(|e| AgpkError::new(AgpkErrorCode::Io, format!("mkdir {}: {e}", dst.display())))?;
    for ent in fs::read_dir(src)
        .map_err(|e| AgpkError::new(AgpkErrorCode::Io, format!("read_dir: {e}")))?
    {
        let ent = ent.map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        let from = ent.path();
        let to = dst.join(ent.file_name());
        if from.is_dir() {
            copy_dir_all(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| {
                AgpkError::new(
                    AgpkErrorCode::Io,
                    format!("copy {} -> {}: {e}", from.display(), to.display()),
                )
            })?;
        }
    }
    Ok(())
}

fn run_install_script(
    package_dir: &Path,
    install_root: &Path,
    m: &AgpkManifest,
) -> Result<(), AgpkError> {
    // Prefer INSTALL file (shell)
    let install_sh = package_dir.join("INSTALL");
    if install_sh.is_file() {
        let status = Command::new("sh")
            .arg(&install_sh)
            .current_dir(package_dir)
            .env("AGPK_INSTALL_ROOT", install_root)
            .env("AGPK_PACKAGE_ID", &m.id)
            .env("AGPK_PACKAGE_VERSION", &m.version)
            .status()
            .map_err(|e| {
                AgpkError::new(AgpkErrorCode::CommandFailed, format!("spawn INSTALL: {e}"))
            })?;
        if !status.success() {
            return Err(AgpkError::new(
                AgpkErrorCode::CommandFailed,
                format!("INSTALL exited {}", status.code().unwrap_or(-1)),
            ));
        }
        return Ok(());
    }
    // Fallback: copy payload
    let payload = package_dir.join("payload");
    if payload.is_dir() {
        copy_dir_all(&payload, install_root)?;
        return Ok(());
    }
    Err(AgpkError::new(
        AgpkErrorCode::InvalidPackage,
        "no INSTALL script and no payload/",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agpk::pack::scaffold_sample;
    use crate::human_session::{save_session, HumanSession, SessionRole};
    use std::sync::Mutex;
    use tempfile::tempdir;

    /// AGENTX_HOME is process-global; serialize lifecycle tests that touch it.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn with_main_home(home: &std::path::Path) {
        std::env::set_var("AGENTX_HOME", home);
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.principal_id = Some("human:agpk-test".into());
        s.office_unlocked = false;
        save_session(home, &s).unwrap();
    }

    #[test]
    fn install_requires_approval() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempdir().unwrap();
        with_main_home(dir.path());
        let store = AgpkStore::new(dir.path().join("agpk"));
        let svc = AgpkService::with_store(store);
        let pkg = dir.path().join("pkg");
        scaffold_sample(&pkg, "demo.hello", "Hello", "1.0.0", false).unwrap();
        let r = svc
            .install(&pkg, &ApprovalInput::default())
            .unwrap();
        assert!(!r.ok);
        assert_eq!(
            r.error.as_ref().unwrap()["error"],
            "approval_unavailable"
        );
        std::env::remove_var("AGENTX_HOME");
    }

    #[test]
    fn install_unsigned_with_ack() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempdir().unwrap();
        with_main_home(dir.path());
        let store = AgpkStore::new(dir.path().join("agpk"));
        let svc = AgpkService::with_store(store);
        let pkg = dir.path().join("pkg");
        scaffold_sample(&pkg, "demo.hello", "Hello", "1.0.0", false).unwrap();
        let r = svc
            .install(
                &pkg,
                &ApprovalInput {
                    confirmed: true,
                    session_approved: true,
                    ack_unsigned: true,
                    actor: Some("human:test".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert!(svc.show("demo.hello").unwrap().install_path.unwrap().exists());
        // A0 C2–C3: install must write command registry; list_commands returns ids
        let cmds = svc.list_commands(Some("demo.hello")).unwrap();
        assert!(
            !cmds.is_empty(),
            "expected registered commands after install, got {cmds:?}"
        );
        assert!(cmds.iter().any(|c| c.id.contains("demo.hello")));
        let faces = svc.list_command_faces().unwrap();
        assert!(faces.iter().any(|f| f.package_id == "demo.hello" && f.command_count >= 1));
        let pkg = svc.show("demo.hello").unwrap();
        assert!(pkg.commands_path.as_ref().map(|p| p.exists()).unwrap_or(false));
        // A0 C4: invoke process driver
        let inv = svc
            .invoke("demo.hello.run", &serde_json::json!({}))
            .unwrap();
        assert_eq!(inv["ok"], true);
        assert!(
            inv["stdout"].as_str().unwrap_or("").contains("agpk_run_ok"),
            "unexpected invoke output: {inv}"
        );
        let rm = svc
            .remove(
                "demo.hello",
                &ApprovalInput {
                    confirmed: true,
                    session_approved: true,
                    ack_unsigned: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(rm.ok);
        assert!(svc.list_commands(None).unwrap().is_empty());
        std::env::remove_var("AGENTX_HOME");
    }

    #[test]
    fn invoke_chrome_engine_navigate_extract_screenshot() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempdir().unwrap();
        with_main_home(dir.path());
        let store = AgpkStore::new(dir.path().join("agpk"));
        let svc = AgpkService::with_store(store);
        let pkg = dir.path().join("pkg");
        // minimal chrome-like package with fake headless engine
        std::fs::create_dir_all(pkg.join("payload/chrome-linux")).unwrap();
        let eng = pkg.join("payload/chrome-linux/headless_shell");
        std::fs::write(
            &eng,
            r#"#!/bin/sh
# fake headless_shell for unit tests
for a in "$@"; do
  case "$a" in
    --version) echo "Chromium Fake 99.0"; exit 0 ;;
    --dump-dom) DUMP=1 ;;
    --screenshot=*) touch "${a#--screenshot=}" ; printf '\x89PNG\r\n\x1a\n' > "${a#--screenshot=}"; dd if=/dev/zero bs=1 count=200 2>/dev/null >> "${a#--screenshot=}" ;;
    http*|https*) URL=$a ;;
  esac
done
if [ -n "$DUMP" ]; then
  printf '%s\n' "<html><head><title>Example Domain</title></head><body><p>Example Domain</p></body></html>"
fi
exit 0
"#,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&eng).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&eng, perms).unwrap();
        }
        std::fs::write(
            pkg.join("agpk.json"),
            r#"{"agpk_version":"1.0","id":"org.chromium.fake","name":"Fake Chromium","version":"1.0.0","source_class":"agent_package","os":["linux"],"arch":["x86_64"],"ahcp":{"signed":false,"surface":"surface.json","badge":"full"},"lifecycle":{"install":{"method":"cli","entry":["sh","INSTALL"]},"uninstall":{"method":"cli","entry":["sh","UNINSTALL"]}},"cli":{"apt_style":true,"provides":["org.chromium.fake"]}}"#,
        )
        .unwrap();
        std::fs::write(
            pkg.join("agent-commands.json"),
            r#"{"schema":"agpk.agent-commands.v1","package_id":"org.chromium.fake","version":"1.0.0","driver":{"kind":"agentx_chrome_tools"},"commands":[{"id":"chrome.nav.open_url","alias":"browser.navigate"},{"id":"chrome.page.extract_text","alias":"browser.extract_text"},{"id":"chrome.page.screenshot","alias":"browser.screenshot"}]}"#,
        )
        .unwrap();
        std::fs::write(pkg.join("AGENT_CAPABILITIES.md"), "# fake chrome\n").unwrap();
        std::fs::write(pkg.join("surface.json"), r#"{"ahcp_version":"1.0.0","badge":"full","commands":[]}"#).unwrap();
        std::fs::write(
            pkg.join("INSTALL"),
            r#"#!/bin/sh
set -e
ROOT="${AGPK_INSTALL_ROOT:?}"
PKG_DIR="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$ROOT"
cp -a "$PKG_DIR/payload/." "$ROOT/"
cp -a "$PKG_DIR/agent-commands.json" "$ROOT/" 2>/dev/null || true
BIN="$ROOT/chrome-linux/headless_shell"
chmod +x "$BIN" 2>/dev/null || true
cat > "$ROOT/agentnet.browser.env" <<EOF
export AGENTX_BROWSER_BINARY=$BIN
EOF
"#,
        )
        .unwrap();
        std::fs::write(pkg.join("UNINSTALL"), "#!/bin/sh\nrm -rf \"$AGPK_INSTALL_ROOT\"\n").unwrap();
        // digests optional for install path
        std::fs::write(pkg.join("DIGESTS"), "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for f in ["INSTALL", "UNINSTALL"] {
                let p = pkg.join(f);
                let mut perms = std::fs::metadata(&p).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(&p, perms).unwrap();
            }
        }
        let r = svc
            .install(
                &pkg,
                &ApprovalInput {
                    confirmed: true,
                    session_approved: true,
                    ack_unsigned: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(r.ok, "{:?}", r.error);
        let nav = svc
            .invoke(
                "chrome.nav.open_url",
                &serde_json::json!({ "url": "https://example.com" }),
            )
            .unwrap();
        assert_eq!(nav["ok"], true, "{nav}");
        assert!(
            nav["title"].as_str().unwrap_or("").contains("Example"),
            "{nav}"
        );
        let ext = svc
            .invoke(
                "chrome.page.extract_text",
                &serde_json::json!({ "url": "https://example.com" }),
            )
            .unwrap();
        assert_eq!(ext["ok"], true, "{ext}");
        assert!(ext["dom_bytes"].as_u64().unwrap_or(0) > 10, "{ext}");
        let shot = svc
            .invoke(
                "chrome.page.screenshot",
                &serde_json::json!({ "url": "https://example.com" }),
            )
            .unwrap();
        assert_eq!(shot["ok"], true, "{shot}");
        assert!(shot["screenshot_bytes"].as_u64().unwrap_or(0) >= 100, "{shot}");
        std::env::remove_var("AGENTX_HOME");
    }

    #[test]
    fn install_rejects_package_without_command_face() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempdir().unwrap();
        with_main_home(dir.path());
        let store = AgpkStore::new(dir.path().join("agpk"));
        let svc = AgpkService::with_store(store);
        let pkg = dir.path().join("pkg");
        scaffold_sample(&pkg, "demo.bare", "Bare", "1.0.0", false).unwrap();
        // strip command face after scaffold
        let _ = std::fs::remove_file(pkg.join("agent-commands.json"));
        let _ = std::fs::remove_file(pkg.join("AGENT_CAPABILITIES.md"));
        // digests stale — recreate minimal valid structure without face
        let r = svc.install(
            &pkg,
            &ApprovalInput {
                confirmed: true,
                session_approved: true,
                ack_unsigned: true,
                ..Default::default()
            },
        );
        // may fail at validate path inside plan/install — either Err or !ok receipt
        match r {
            Ok(lr) => assert!(
                !lr.ok
                    || lr
                        .error
                        .as_ref()
                        .map(|e| e.to_string().contains("command") || e.to_string().contains("agent-commands"))
                        .unwrap_or(false),
                "expected failure without command face: {lr:?}"
            ),
            Err(e) => {
                let s = e.to_string();
                assert!(
                    s.contains("agent-commands") || s.contains("command") || s.contains("usage"),
                    "unexpected err: {s}"
                );
            }
        }
        assert!(svc.list_commands(None).unwrap().is_empty());
        std::env::remove_var("AGENTX_HOME");
    }

    #[test]
    fn install_unsigned_without_ack_fails() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempdir().unwrap();
        with_main_home(dir.path());
        let store = AgpkStore::new(dir.path().join("agpk"));
        let svc = AgpkService::with_store(store);
        let pkg = dir.path().join("pkg");
        scaffold_sample(&pkg, "demo.u", "U", "1.0.0", false).unwrap();
        let r = svc
            .install(
                &pkg,
                &ApprovalInput {
                    confirmed: true,
                    session_approved: true,
                    ack_unsigned: false,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(!r.ok);
        assert_eq!(r.error.as_ref().unwrap()["error"], "unsigned_ack_required");
        std::env::remove_var("AGENTX_HOME");
    }

    #[test]
    fn install_rejected_for_guest_session() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempdir().unwrap();
        std::env::set_var("AGENTX_HOME", dir.path());
        // 显式 guest 会话
        save_session(dir.path(), &HumanSession::guest()).unwrap();
        let store = AgpkStore::new(dir.path().join("agpk"));
        let svc = AgpkService::with_store(store);
        let pkg = dir.path().join("pkg");
        scaffold_sample(&pkg, "demo.guest", "G", "1.0.0", false).unwrap();
        let err = svc
            .install(
                &pkg,
                &ApprovalInput {
                    confirmed: true,
                    session_approved: true,
                    ack_unsigned: true,
                    ..Default::default()
                },
            )
            .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("main account") || msg.contains("guest"),
            "unexpected: {msg}"
        );
        std::env::remove_var("AGENTX_HOME");
    }
}
