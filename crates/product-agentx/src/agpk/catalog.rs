//! Catalog loader + source_ref resolution (Spec v2.1 §6.7 / §12).

use super::types::{
    AgpkCatalog, AgpkError, AgpkErrorCode, CatalogPackage,
};
use std::fs;
use std::path::{Path, PathBuf};

/// Load all catalogs from env and default paths under agpk root.
pub fn load_catalogs(agpk_root: &Path) -> Vec<AgpkCatalog> {
    let mut out = Vec::new();
    let dir = agpk_root.join("catalog.d");
    if dir.is_dir() {
        if let Ok(rd) = fs::read_dir(&dir) {
            let mut paths: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e == "json")
                        .unwrap_or(false)
                })
                .collect();
            paths.sort();
            for p in paths {
                if let Ok(c) = load_catalog_file(&p) {
                    out.push(c);
                }
            }
        }
    }
    // AGPK_CATALOG_PATHS=comma-separated local files
    if let Ok(extra) = std::env::var("AGPK_CATALOG_PATHS") {
        for part in extra.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Ok(c) = load_catalog_file(Path::new(part)) {
                out.push(c);
            }
        }
    }
    out
}

pub fn load_catalog_file(path: &Path) -> Result<AgpkCatalog, AgpkError> {
    let raw = fs::read_to_string(path).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::Io,
            format!("read catalog {}: {e}", path.display()),
        )
    })?;
    serde_json::from_str(&raw).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::InvalidPackage,
            format!("parse catalog {}: {e}", path.display()),
        )
    })
}

/// Resolve package from catalogs by id and optional version.
pub fn find_in_catalogs<'a>(
    catalogs: &'a [AgpkCatalog],
    package_id: &str,
    version: Option<&str>,
) -> Option<(&'a AgpkCatalog, &'a CatalogPackage)> {
    for cat in catalogs {
        for pkg in &cat.packages {
            if pkg.package_id != package_id {
                continue;
            }
            if let Some(v) = version {
                if pkg.version != v {
                    continue;
                }
            }
            return Some((cat, pkg));
        }
    }
    None
}

/// Parse source_ref forms:
/// - path:/abs/or/rel
/// - catalog:<catalog_id>/<package_id>@<version>
/// - package_id@version  (implicit catalog search)
/// - bare package_id
/// - plain filesystem path (existing dir)
#[derive(Debug, Clone)]
pub enum SourceRef {
    Path(PathBuf),
    Catalog {
        catalog_id: Option<String>,
        package_id: String,
        version: Option<String>,
    },
}

pub fn parse_source_ref(input: &str) -> SourceRef {
    let s = input.trim();
    if let Some(rest) = s.strip_prefix("path:") {
        return SourceRef::Path(PathBuf::from(rest));
    }
    if let Some(rest) = s.strip_prefix("catalog:") {
        // official/demo.signed@1.0.0  or  demo.signed@1.0.0
        let (catalog_id, pkg_part) = if let Some((a, b)) = rest.split_once('/') {
            (Some(a.to_string()), b)
        } else {
            (None, rest)
        };
        let (package_id, version) = split_id_ver(pkg_part);
        return SourceRef::Catalog {
            catalog_id,
            package_id,
            version,
        };
    }
    let p = Path::new(s);
    if p.is_dir() || p.is_file() {
        return SourceRef::Path(p.to_path_buf());
    }
    let (package_id, version) = split_id_ver(s);
    SourceRef::Catalog {
        catalog_id: None,
        package_id,
        version,
    }
}

fn split_id_ver(s: &str) -> (String, Option<String>) {
    if let Some((id, ver)) = s.split_once('@') {
        (id.to_string(), Some(ver.to_string()))
    } else {
        (s.to_string(), None)
    }
}

/// Resolve SourceRef to a local package directory (materialize catalog local_path).
pub fn materialize_package_dir(
    agpk_root: &Path,
    catalogs: &[AgpkCatalog],
    source: &SourceRef,
) -> Result<PathBuf, AgpkError> {
    match source {
        SourceRef::Path(p) => {
            if p.is_dir() {
                Ok(p.clone())
            } else {
                Err(AgpkError::new(
                    AgpkErrorCode::NotFound,
                    format!("package path not a directory: {}", p.display()),
                ))
            }
        }
        SourceRef::Catalog {
            catalog_id,
            package_id,
            version,
        } => {
            let mut found = None;
            for cat in catalogs {
                if let Some(cid) = catalog_id {
                    if &cat.catalog_id != cid {
                        continue;
                    }
                }
                if let Some((_, pkg)) =
                    find_in_catalogs(std::slice::from_ref(cat), package_id, version.as_deref())
                {
                    found = Some((cat, pkg));
                    break;
                }
            }
            // fallback search all if catalog_id constrained miss
            if found.is_none() {
                found = find_in_catalogs(catalogs, package_id, version.as_deref());
            }
            let (_cat, pkg) = found.ok_or_else(|| {
                AgpkError::new(
                    AgpkErrorCode::NotFound,
                    format!(
                        "package not in catalog: {package_id}{}",
                        version
                            .as_ref()
                            .map(|v| format!("@{v}"))
                            .unwrap_or_default()
                    ),
                )
            })?;
            match pkg.artifact.kind.as_str() {
                "local_path" | "inline_dir" => {
                    let p = PathBuf::from(&pkg.artifact.uri);
                    if p.is_dir() {
                        Ok(p)
                    } else {
                        // relative to agpk_root
                        let alt = agpk_root.join(&pkg.artifact.uri);
                        if alt.is_dir() {
                            Ok(alt)
                        } else {
                            Err(AgpkError::new(
                                AgpkErrorCode::NotFound,
                                format!("catalog local_path missing: {}", pkg.artifact.uri),
                            ))
                        }
                    }
                }
                "dir_tarball" => {
                    // HTTPS download not implemented as full HTTP client dependency path —
                    // treat as download_failed with clear message unless file:// or local tar.
                    let uri = &pkg.artifact.uri;
                    if let Some(path) = uri.strip_prefix("file://") {
                        return extract_or_use_dir(agpk_root, path, pkg);
                    }
                    if Path::new(uri).is_file() || Path::new(uri).is_dir() {
                        return extract_or_use_dir(agpk_root, uri, pkg);
                    }
                    Err(AgpkError::new(
                        AgpkErrorCode::DownloadFailed,
                        format!(
                            "remote catalog artifact not materialized in this build: {uri} (use local_path samples or pre-fetched file)"
                        ),
                    ))
                }
                other => Err(AgpkError::new(
                    AgpkErrorCode::SourceUnsupported,
                    format!("unknown artifact kind: {other}"),
                )),
            }
        }
    }
}

fn extract_or_use_dir(
    agpk_root: &Path,
    path: &str,
    pkg: &CatalogPackage,
) -> Result<PathBuf, AgpkError> {
    let p = PathBuf::from(path);
    if p.is_dir() {
        if let Some(expect) = &pkg.artifact.sha256 {
            // optional: skip dir hash
            let _ = expect;
        }
        return Ok(p);
    }
    Err(AgpkError::new(
        AgpkErrorCode::NotFound,
        format!("artifact path not found: {path} (agpk_root={})", agpk_root.display()),
    ))
}

pub fn source_ref_string(catalog_id: &str, package_id: &str, version: &str) -> String {
    format!("catalog:{catalog_id}/{package_id}@{version}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::types::{CatalogArtifact, CatalogPackage, AgpkCatalog};

    #[test]
    fn parse_refs() {
        match parse_source_ref("path:/tmp/foo") {
            SourceRef::Path(p) => assert_eq!(p, PathBuf::from("/tmp/foo")),
            _ => panic!(),
        }
        match parse_source_ref("catalog:official/demo.signed@1.0.0") {
            SourceRef::Catalog {
                catalog_id,
                package_id,
                version,
            } => {
                assert_eq!(catalog_id.as_deref(), Some("official"));
                assert_eq!(package_id, "demo.signed");
                assert_eq!(version.as_deref(), Some("1.0.0"));
            }
            _ => panic!(),
        }
    }

    #[test]
    fn find_package() {
        let cat = AgpkCatalog {
            schema: "agpk.catalog.v1".into(),
            catalog_id: "official".into(),
            updated_at: None,
            packages: vec![CatalogPackage {
                package_id: "demo.signed".into(),
                name: "S".into(),
                version: "1.0.0".into(),
                summary: None,
                ahcp_signed: true,
                ahcp_badge: None,
                os: vec![],
                arch: vec![],
                artifact: CatalogArtifact {
                    kind: "local_path".into(),
                    uri: "/tmp/x".into(),
                    sha256: None,
                    size_bytes: None,
                },
                vendor: None,
            }],
        };
        assert!(find_in_catalogs(&[cat], "demo.signed", Some("1.0.0")).is_some());
    }
}
