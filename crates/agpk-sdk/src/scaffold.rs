use crate::error::{AgpkSdkError, Result};
use crate::pack::pack_package;
use crate::surface::write_surface_scaffold;
use crate::types::*;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct ScaffoldOpts {
    pub id: String,
    pub name: String,
    pub version: String,
    pub signed: bool,
    pub vendor_name: String,
    /// `software` (default) | `iot_edge` | `engine` | …
    pub capability_domain: String,
    /// `core` | `ui` | `adapter`
    pub package_kind: String,
}

impl Default for ScaffoldOpts {
    fn default() -> Self {
        Self {
            id: "vendor.app".into(),
            name: "App".into(),
            version: "1.0.0".into(),
            signed: false,
            vendor_name: "Vendor".into(),
            capability_domain: "software".into(),
            package_kind: "core".into(),
        }
    }
}

/// Create an agent-first AGPK package directory (C1 command face) and pack it.
pub fn scaffold_package(dir: &Path, opts: &ScaffoldOpts) -> Result<()> {
    fs::create_dir_all(dir.join("payload")).map_err(|e| AgpkSdkError::Io(e.to_string()))?;
    let iot = opts.capability_domain == "iot_edge";
    let mut ahcp = AhcpMeta {
        signed: opts.signed,
        surface: None,
        badge: Some(if opts.signed {
            "partial".into()
        } else {
            "none".into()
        }),
        signature: if opts.signed {
            Some("dev-signature".into())
        } else {
            None
        },
    };
    if opts.signed {
        write_surface_scaffold(dir, &opts.id, &opts.vendor_name)?;
        ahcp.surface = Some("surface.json".into());
    }

    let depends = if opts.package_kind == "ui" {
        let core_id = if opts.id.ends_with(".ui") {
            format!("{}.core", opts.id.trim_end_matches(".ui"))
        } else {
            format!("{}.core", opts.id)
        };
        let core_id = core_id.replace(".core.core", ".core");
        vec![DependEntry::Spec {
            package_id: core_id,
            version: Some(">=1.0.0".into()),
        }]
    } else {
        vec![]
    };

    let edge = if iot {
        Some(EdgePackageMeta {
            transports: vec!["mqtt".into(), "coap".into()],
            gateway_required: Some(true),
            note: Some(
                "Agent-first IoT/edge bridge — list/read/write/acl via agpk.invoke".into(),
            ),
        })
    } else {
        None
    };

    let manifest = AgpkManifest {
        agpk_version: AGPK_FORMAT_VERSION.into(),
        id: opts.id.clone(),
        name: opts.name.clone(),
        version: opts.version.clone(),
        package_kind: Some(opts.package_kind.clone()),
        capability_domain: Some(opts.capability_domain.clone()),
        os: vec![
            "agentos-x-desktop".into(),
            "agentos-x-server".into(),
        ],
        arch: vec!["x86_64".into(), "aarch64".into()],
        vendor: Some(AgpkVendor {
            name: opts.vendor_name.clone(),
            url: Some("https://www.aiagentnet.cloud".into()),
        }),
        source_class: "agent_package".into(),
        ahcp,
        lifecycle: LifecycleSpec {
            install: Some(LifecycleEntry {
                method: "cli".into(),
                entry: vec![
                    "sh".into(),
                    "-c".into(),
                    "cp -R payload/* \"$AGPK_INSTALL_ROOT/\"".into(),
                ],
            }),
            uninstall: Some(LifecycleEntry {
                method: "cli".into(),
                entry: vec![
                    "sh".into(),
                    "-c".into(),
                    "rm -rf \"$AGPK_INSTALL_ROOT\"".into(),
                ],
            }),
            upgrade: None,
            verify: None,
        },
        cli: CliSpec {
            apt_style: true,
            provides: vec![opts.id.clone()],
        },
        depends,
        conflicts: vec![],
        description: Some(if iot {
            format!(
                "IoT/edge agent package {} — device list/read/write/acl via command face",
                opts.name
            )
        } else {
            format!("AGPK package {}", opts.name)
        }),
        locale: Some(LocaleSpec::default()),
        edge,
    };
    fs::write(
        dir.join("agpk.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .map_err(|e| AgpkSdkError::Io(e.to_string()))?;

    // payload drivers
    if iot {
        write_iot_payload(dir, &opts.id)?;
    } else {
        fs::write(
            dir.join("payload").join("run.sh"),
            format!("#!/bin/sh\necho \"agpk_run_ok {}\"\n", opts.id),
        )
        .map_err(|e| AgpkSdkError::Io(e.to_string()))?;
        fs::write(
            dir.join("payload").join("status.sh"),
            format!("#!/bin/sh\necho \"agpk_status_ok {}\"\n", opts.id),
        )
        .map_err(|e| AgpkSdkError::Io(e.to_string()))?;
        fs::write(
            dir.join("payload").join("README.txt"),
            format!("{} {}\n", opts.name, opts.version),
        )
        .map_err(|e| AgpkSdkError::Io(e.to_string()))?;
    }

    fs::write(
        dir.join("INSTALL"),
        "#!/bin/sh\nset -e\nmkdir -p \"$AGPK_INSTALL_ROOT\"\ncp -R payload/* \"$AGPK_INSTALL_ROOT/\"\n",
    )
    .map_err(|e| AgpkSdkError::Io(e.to_string()))?;
    fs::write(
        dir.join("UNINSTALL"),
        "#!/bin/sh\nset -e\nrm -rf \"$AGPK_INSTALL_ROOT\"\n",
    )
    .map_err(|e| AgpkSdkError::Io(e.to_string()))?;

    // C1 command face
    let cmds = if iot {
        iot_agent_commands(&opts.id, &opts.version)
    } else {
        software_agent_commands(&opts.id, &opts.version)
    };
    fs::write(
        dir.join("agent-commands.json"),
        serde_json::to_string_pretty(&cmds).unwrap(),
    )
    .map_err(|e| AgpkSdkError::Io(e.to_string()))?;

    let usage = if iot {
        format!(
            r#"# Agent capabilities — {name} (IoT / edge)

After install on AgentOS X:

1. `agpk.list_commands` / `agentx agpk list-commands --package-id {id}`
2. Invoke device surface (agent-first):
   - `{id}.device.list` — discover nodes
   - `{id}.device.read` — read telemetry / attributes
   - `{id}.device.write` — actuate / write (risk high · human gate)
   - `{id}.device.acl.get` / `{id}.device.acl.set` — access control
   - `{id}.device.subscribe` — event stream (optional)

Driver: `agentx_edge_transport`. Env: `AGPK_EDGE_OP`, `AGPK_INVOKE_ARGS_JSON`.
Human review: projection.* — no GUI primary path for device ops.
Credentials: never ship secrets inside the package tarball.
"#,
            name = opts.name,
            id = opts.id
        )
    } else {
        format!(
            r#"# Agent capabilities — {name}

After install:

1. `agpk.list_commands` / tool `agpk.list_commands`
2. `agpk.invoke` with `{id}.run` or `{id}.status`

Human review via projection.* if needed.
"#,
            name = opts.name,
            id = opts.id
        )
    };
    fs::write(dir.join("AGENT_CAPABILITIES.md"), usage)
        .map_err(|e| AgpkSdkError::Io(e.to_string()))?;
    fs::write(dir.join("USAGE.md"), "# See AGENT_CAPABILITIES.md\n")
        .map_err(|e| AgpkSdkError::Io(e.to_string()))?;

    pack_package(dir)?;
    Ok(())
}

fn software_agent_commands(id: &str, version: &str) -> serde_json::Value {
    serde_json::json!({
        "schema": "agpk.agent-commands.v1",
        "package_id": id,
        "version": version,
        "driver": {
            "kind": "process",
            "description": "sample package command face — invoke via agpk.invoke"
        },
        "functional_parity": {
            "domain": "sample",
            "gui_not_aligned": ["display cosmetics"],
            "command_count": 2
        },
        "commands": [
            {
                "id": format!("{id}.run"),
                "title": "Primary sample action",
                "group": "core",
                "risk": "low",
                "entry": ["sh", "run.sh"]
            },
            {
                "id": format!("{id}.status"),
                "title": "Status probe",
                "group": "core",
                "risk": "low",
                "entry": ["sh", "status.sh"]
            }
        ]
    })
}

fn iot_agent_commands(id: &str, version: &str) -> serde_json::Value {
    serde_json::json!({
        "schema": "agpk.agent-commands.v1",
        "package_id": id,
        "version": version,
        "driver": {
            "kind": "agentx_edge_transport",
            "description": "IoT/edge device bridge — MQTT/CoAP class ops via process entry + AGPK_EDGE_OP"
        },
        "device_face": {
            "schema": "agpk.device-face.v1",
            "transports": ["mqtt", "coap"],
            "access": {
                "read": true,
                "write": true,
                "acl": true,
                "subscribe": true
            },
            "risk_default": "elevated"
        },
        "functional_parity": {
            "domain": "iot_edge",
            "gui_not_aligned": ["vendor mobile app UI"],
            "command_count": 6
        },
        "commands": [
            {
                "id": format!("{id}.device.list"),
                "title": "List reachable devices/nodes",
                "group": "discovery",
                "risk": "low",
                "entry": ["sh", "edge-driver.sh", "list"]
            },
            {
                "id": format!("{id}.device.read"),
                "title": "Read device attribute/telemetry",
                "group": "telemetry",
                "risk": "low",
                "entry": ["sh", "edge-driver.sh", "read"]
            },
            {
                "id": format!("{id}.device.write"),
                "title": "Write / actuate device",
                "group": "actuation",
                "risk": "high",
                "entry": ["sh", "edge-driver.sh", "write"]
            },
            {
                "id": format!("{id}.device.acl.get"),
                "title": "Get device access-control policy",
                "group": "access_control",
                "risk": "medium",
                "entry": ["sh", "edge-driver.sh", "acl_get"]
            },
            {
                "id": format!("{id}.device.acl.set"),
                "title": "Set device access-control policy",
                "group": "access_control",
                "risk": "critical",
                "entry": ["sh", "edge-driver.sh", "acl_set"]
            },
            {
                "id": format!("{id}.device.subscribe"),
                "title": "Subscribe device event stream",
                "group": "stream",
                "risk": "low",
                "entry": ["sh", "edge-driver.sh", "subscribe"]
            }
        ]
    })
}

fn write_iot_payload(dir: &Path, id: &str) -> Result<()> {
    let body = format!(
        r#"#!/bin/sh
# Stub edge driver — replace with real MQTT/CoAP/Modbus bridge.
# Platform injects AGPK_PACKAGE_ID AGPK_COMMAND_ID AGPK_EDGE_OP AGPK_INVOKE_ARGS_JSON.
set -e
OP="${{1:-${{AGPK_EDGE_OP:-other}}}}"
PKG="{id}"
case "$OP" in
  list)
    printf '%s\n' "{{ \"ok\": true, \"package_id\": \"$PKG\", \"edge_op\": \"list\", \"devices\": [] }}"
    ;;
  read)
    printf '%s\n' "{{ \"ok\": true, \"package_id\": \"$PKG\", \"edge_op\": \"read\", \"attrs\": {{}} }}"
    ;;
  write)
    printf '%s\n' "{{ \"ok\": true, \"package_id\": \"$PKG\", \"edge_op\": \"write\", \"applied\": true }}"
    ;;
  acl_get)
    printf '%s\n' "{{ \"ok\": true, \"package_id\": \"$PKG\", \"edge_op\": \"acl_get\", \"acl\": {{}} }}"
    ;;
  acl_set)
    printf '%s\n' "{{ \"ok\": true, \"package_id\": \"$PKG\", \"edge_op\": \"acl_set\", \"applied\": true }}"
    ;;
  subscribe)
    printf '%s\n' "{{ \"ok\": true, \"package_id\": \"$PKG\", \"edge_op\": \"subscribe\", \"stream\": \"stub\" }}"
    ;;
  *)
    printf '%s\n' "{{ \"ok\": false, \"error\": \"unknown_op\", \"op\": \"$OP\" }}"
    exit 2
    ;;
esac
"#,
        id = id
    );
    fs::write(dir.join("payload").join("edge-driver.sh"), body)
        .map_err(|e| AgpkSdkError::Io(e.to_string()))?;
    fs::write(
        dir.join("payload").join("README.txt"),
        format!(
            "{id} IoT/edge stub driver\nReplace edge-driver.sh with real transport bridge.\n",
            id = id
        ),
    )
    .map_err(|e| AgpkSdkError::Io(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn scaffold_unsigned_software_ok() {
        let d = tempdir().unwrap();
        let pkg = d.path().join("p");
        scaffold_package(
            &pkg,
            &ScaffoldOpts {
                id: "t.app".into(),
                name: "T".into(),
                version: "0.1.0".into(),
                signed: false,
                vendor_name: "T".into(),
                capability_domain: "software".into(),
                package_kind: "core".into(),
            },
        )
        .unwrap();
        let r = crate::validate_package(&pkg).unwrap();
        assert!(r.ok, "{:?}", r.errors);
        assert!(pkg.join("agent-commands.json").is_file());
    }

    #[test]
    fn scaffold_iot_edge_ok() {
        let d = tempdir().unwrap();
        let pkg = d.path().join("iot");
        scaffold_package(
            &pkg,
            &ScaffoldOpts {
                id: "vendor.mqtt.bridge".into(),
                name: "MQTT Bridge".into(),
                version: "0.1.0".into(),
                signed: false,
                vendor_name: "Vendor".into(),
                capability_domain: "iot_edge".into(),
                package_kind: "core".into(),
            },
        )
        .unwrap();
        let r = crate::validate_package(&pkg).unwrap();
        assert!(r.ok, "{:?}", r.errors);
        let raw = fs::read_to_string(pkg.join("agent-commands.json")).unwrap();
        assert!(raw.contains("device_face"));
        assert!(raw.contains("agentx_edge_transport"));
        assert!(raw.contains("device.read"));
    }

    #[test]
    fn missing_command_face_fails() {
        let d = tempdir().unwrap();
        let pkg = d.path().join("bare");
        fs::create_dir_all(pkg.join("payload")).unwrap();
        fs::write(
            pkg.join("agpk.json"),
            r#"{"agpk_version":"1.0","id":"bare","name":"B","version":"1.0.0","source_class":"agent_package"}"#,
        )
        .unwrap();
        fs::write(pkg.join("INSTALL"), "#!/bin/sh\n").unwrap();
        fs::write(pkg.join("UNINSTALL"), "#!/bin/sh\n").unwrap();
        fs::write(pkg.join("payload").join("x"), "x").unwrap();
        crate::write_digests(&pkg).unwrap();
        let r = crate::validate_package(&pkg).unwrap();
        assert!(!r.ok);
        assert!(r.errors.iter().any(|e| e.contains("agent-commands")));
    }

    #[test]
    fn ui_without_depends_fails() {
        let d = tempdir().unwrap();
        let pkg = d.path().join("ui");
        scaffold_package(
            &pkg,
            &ScaffoldOpts {
                id: "vendor.app.ui".into(),
                name: "UI".into(),
                version: "0.1.0".into(),
                signed: false,
                vendor_name: "V".into(),
                capability_domain: "software".into(),
                package_kind: "ui".into(),
            },
        )
        .unwrap();
        // strip depends
        let mut m: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(pkg.join("agpk.json")).unwrap()).unwrap();
        m["depends"] = serde_json::json!([]);
        fs::write(pkg.join("agpk.json"), serde_json::to_string_pretty(&m).unwrap()).unwrap();
        crate::write_digests(&pkg).unwrap();
        let r = crate::validate_package(&pkg).unwrap();
        assert!(!r.ok);
        assert!(r.errors.iter().any(|e| e.contains("depends")));
    }
}
