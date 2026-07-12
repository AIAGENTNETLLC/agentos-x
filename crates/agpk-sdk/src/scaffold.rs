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
}

impl Default for ScaffoldOpts {
    fn default() -> Self {
        Self {
            id: "vendor.app".into(),
            name: "App".into(),
            version: "1.0.0".into(),
            signed: false,
            vendor_name: "Vendor".into(),
        }
    }
}

/// Create a minimal AGPK package directory and pack it.
pub fn scaffold_package(dir: &Path, opts: &ScaffoldOpts) -> Result<()> {
    fs::create_dir_all(dir.join("payload")).map_err(|e| AgpkSdkError::Io(e.to_string()))?;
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
    let manifest = AgpkManifest {
        agpk_version: AGPK_FORMAT_VERSION.into(),
        id: opts.id.clone(),
        name: opts.name.clone(),
        version: opts.version.clone(),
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
        depends: vec![],
        conflicts: vec![],
        description: Some(format!("AGPK package {}", opts.name)),
    };
    fs::write(
        dir.join("agpk.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .map_err(|e| AgpkSdkError::Io(e.to_string()))?;
    fs::write(
        dir.join("payload").join("README.txt"),
        format!("{} {}\n", opts.name, opts.version),
    )
    .map_err(|e| AgpkSdkError::Io(e.to_string()))?;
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
    pack_package(dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn scaffold_unsigned_ok() {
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
            },
        )
        .unwrap();
        let r = crate::validate_package(&pkg).unwrap();
        assert!(r.ok, "{:?}", r.errors);
    }
}
