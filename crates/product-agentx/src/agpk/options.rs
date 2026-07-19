//! list_options aggregation (Spec v2.1 §12).

use super::approval::unsigned_security_prompt;
use super::catalog::{fetch_share_sources_list, load_catalogs, share_source_ref, source_ref_string};
use super::gate::{create_options_gate, GateStore};
use super::preinstall::discover_preinstalls;
use super::store::AgpkStore;
use super::types::{AgpkError, AgpkGate, AgpkOption};

/// Build options from preinstall + installed + catalogs; create session gate.
pub fn list_options(
    store: &AgpkStore,
    query: Option<&str>,
    conversation_id: Option<String>,
    locale: &str,
    include_installed: bool,
) -> Result<AgpkGate, AgpkError> {
    super::catalog::apply_agentx_sources_env();
    store.ensure_layout()?;
    let mut options: Vec<AgpkOption> = Vec::new();

    // Preinstall
    for pre in discover_preinstalls() {
        let mut actions = vec![];
        if pre.replaceable {
            actions.push("upgrade".into());
        }
        // immutable cannot remove
        if !pre.immutable {
            actions.push("remove".into());
        }
        options.push(AgpkOption {
            option_id: String::new(),
            ordinal: 0,
            title: pre.name.clone(),
            summary: Some(format!("preinstall {}", pre.kind)),
            package_id: pre.package_id.clone(),
            version: pre.version.clone(),
            source: "preinstall".into(),
            source_ref: format!("preinstall:{}", pre.package_id),
            ahcp_signed: true,
            ahcp_badge: Some("platform".into()),
            installed: true,
            installed_version: Some(pre.version.clone()),
            replaceable: pre.replaceable,
            immutable: pre.immutable,
            actions_allowed: actions,
            security_prompt: None,
            size_bytes: None,
            vendor_name: Some("AgentNet".into()),
            os: vec!["agentos-x-desktop".into(), "agentos-x-server".into()],
            arch: vec![],
            provider_trust: None,
            risk_flag: None,
            scan_summary: None,
            registration_channel: None,
        });
    }

    // Installed agent packages
    if include_installed {
        for inst in store.list()? {
            if options.iter().any(|o| o.package_id == inst.package_id) {
                continue;
            }
            options.push(AgpkOption {
                option_id: String::new(),
                ordinal: 0,
                title: inst.name.clone(),
                summary: Some("installed".into()),
                package_id: inst.package_id.clone(),
                version: inst.version.clone(),
                source: inst.source.clone(),
                source_ref: format!("installed:{}", inst.package_id),
                ahcp_signed: inst.ahcp_signed,
                ahcp_badge: None,
                installed: true,
                installed_version: Some(inst.version.clone()),
                replaceable: inst.replaceable,
                immutable: inst.immutable,
                actions_allowed: if inst.immutable {
                    vec![]
                } else {
                    vec!["remove".into(), "upgrade".into()]
                },
                security_prompt: None,
                size_bytes: None,
                vendor_name: None,
                os: vec![],
                arch: vec![],
                provider_trust: None,
                risk_flag: None,
                scan_summary: None,
                registration_channel: None,
            });
        }
    }

    // Catalog packages (installable)
    let catalogs = load_catalogs(store.root());
    for cat in &catalogs {
        for pkg in &cat.packages {
            // skip if already listed as installed same version for install action focus
            let already = options.iter().any(|o| {
                o.package_id == pkg.package_id && o.installed_version.as_deref() == Some(&pkg.version)
            });
            let source_ref = source_ref_string(&cat.catalog_id, &pkg.package_id, &pkg.version);
            let unsigned = !pkg.ahcp_signed;
            options.push(AgpkOption {
                option_id: String::new(),
                ordinal: 0,
                title: pkg.name.clone(),
                summary: pkg.summary.clone(),
                package_id: pkg.package_id.clone(),
                version: pkg.version.clone(),
                source: "agent_package".into(),
                source_ref,
                ahcp_signed: pkg.ahcp_signed,
                ahcp_badge: pkg.ahcp_badge.clone(),
                installed: already,
                installed_version: if already {
                    Some(pkg.version.clone())
                } else {
                    None
                },
                replaceable: true,
                immutable: false,
                actions_allowed: if already {
                    vec!["upgrade".into(), "remove".into()]
                } else {
                    vec!["install".into()]
                },
                security_prompt: if unsigned {
                    Some(unsigned_security_prompt(&pkg.package_id, &pkg.name))
                } else {
                    None
                },
                size_bytes: pkg.artifact.size_bytes,
                vendor_name: pkg.vendor.as_ref().map(|v| v.name.clone()),
                os: pkg.os.clone(),
                arch: pkg.arch.clone(),
                provider_trust: None,
                risk_flag: None,
                scan_summary: None,
                registration_channel: None,
            });
        }
    }

    // Share software sources (healthy|degraded public list)
    for src in fetch_share_sources_list() {
        let already = options.iter().any(|o| {
            o.package_id == src.package_id && o.installed_version.as_deref() == Some(&src.version)
        });
        let risk = src.risk_flag.clone().unwrap_or_else(|| "elevated".into());
        let trust = src
            .provider_trust
            .clone()
            .unwrap_or_else(|| "unknown".into());
        let mut summary = src.summary.clone();
        if summary.is_empty() {
            summary = format!("share · trust={trust} · risk={risk}");
        } else {
            summary = format!("{summary} · trust={trust} · risk={risk}");
        }
        if let Some(scan) = &src.scan_summary {
            summary = format!("{summary} · scan: {scan}");
        }
        let unsigned = !src.ahcp_signed;
        options.push(AgpkOption {
            option_id: String::new(),
            ordinal: 0,
            title: src.name.clone(),
            summary: Some(summary),
            package_id: src.package_id.clone(),
            version: src.version.clone(),
            source: "agent_package".into(),
            source_ref: share_source_ref(&src.registration_id, &src.version),
            ahcp_signed: src.ahcp_signed,
            ahcp_badge: None,
            installed: already,
            installed_version: if already {
                Some(src.version.clone())
            } else {
                None
            },
            replaceable: true,
            immutable: false,
            actions_allowed: if already {
                vec!["upgrade".into(), "remove".into()]
            } else {
                vec!["install".into()]
            },
            security_prompt: if unsigned {
                Some(unsigned_security_prompt(&src.package_id, &src.name))
            } else {
                None
            },
            size_bytes: None,
            vendor_name: Some(src.vendor_name.clone()),
            os: src.os.clone(),
            arch: src.arch.clone(),
            provider_trust: src.provider_trust.clone(),
            risk_flag: src.risk_flag.clone(),
            scan_summary: src.scan_summary.clone(),
            registration_channel: src.registration_channel.clone(),
        });
    }

    // Query filter
    if let Some(q) = query {
        let q = q.to_ascii_lowercase();
        options.retain(|o| {
            o.package_id.to_ascii_lowercase().contains(&q)
                || o.title.to_ascii_lowercase().contains(&q)
                || o.summary
                    .as_ref()
                    .map(|s| s.to_ascii_lowercase().contains(&q))
                    .unwrap_or(false)
        });
    }

    // Prefer showing installable catalog first in demos: sort by source then package_id
    options.sort_by(|a, b| {
        a.source
            .cmp(&b.source)
            .then(a.package_id.cmp(&b.package_id))
            .then(a.version.cmp(&b.version))
    });

    // Assign ordinals and option_ids
    for (i, o) in options.iter_mut().enumerate() {
        let n = (i + 1) as u32;
        o.ordinal = n;
        o.option_id = format!("opt_{n:02}");
    }

    let gate_store = GateStore::from_agpk_root(store.root());
    let gate = create_options_gate(&gate_store, options, conversation_id.clone(), locale)?;
    if let Some(cid) = conversation_id {
        let _ = gate_store.set_active_for_conversation(&cid, &gate.gate_id);
    }
    Ok(gate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::pack::scaffold_sample;
    use tempfile::tempdir;

    #[test]
    fn list_options_includes_preinstall_and_catalog() {
        let dir = tempdir().unwrap();
        let store = AgpkStore::new(dir.path().join("agpk"));
        store.ensure_layout().unwrap();
        let cat_dir = store.root().join("catalog.d");
        std::fs::create_dir_all(&cat_dir).unwrap();
        let pkg = dir.path().join("sample-pkg");
        scaffold_sample(&pkg, "demo.unsigned", "Unsigned Demo", "1.0.0", false).unwrap();
        let catalog = serde_json::json!({
            "schema": "agpk.catalog.v1",
            "catalog_id": "official",
            "packages": [{
                "package_id": "demo.unsigned",
                "name": "Unsigned Demo",
                "version": "1.0.0",
                "summary": "sample",
                "ahcp_signed": false,
                "ahcp_badge": "none",
                "os": ["agentos-x-desktop"],
                "arch": ["x86_64"],
                "artifact": {
                    "kind": "local_path",
                    "uri": pkg.to_string_lossy(),
                }
            }]
        });
        std::fs::write(
            cat_dir.join("official.json"),
            serde_json::to_string_pretty(&catalog).unwrap(),
        )
        .unwrap();
        let gate = list_options(&store, Some("unsigned"), None, "zh-CN", true).unwrap();
        assert!(!gate.message.options.is_empty());
        assert!(gate
            .message
            .options
            .iter()
            .any(|o| o.package_id == "demo.unsigned"));
        assert!(gate.message.options_fingerprint.starts_with("sha256:"));
    }
}
