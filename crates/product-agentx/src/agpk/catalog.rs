//! Catalog loader + source_ref resolution (Spec v2.1 §6.7 / §12).
//!
//! Artifact materialization:
//! - `local_path` / `inline_dir` → existing package directory
//! - `dir_tarball` → local path | `file://` | HTTPS (reqwest blocking)
//!   download → sha256 verify → extract under `cache/downloads/<sha256>/`

use super::types::{AgpkCatalog, AgpkError, AgpkErrorCode, CatalogPackage};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Load all catalogs from env and default paths under agpk root.
///
/// Order:
/// 1. `$AGENTX_HOME/agpk/catalog.d/*.json` (authoritative when present)
/// 2. `AGPK_CATALOG_PATHS` / `AGPK_CATALOG_URLS`
/// 3. **Dev/default discovery** when `catalog.d` is empty:
///    - `AGPK_SAMPLES_DIR` (+ sibling `agpk-catalog/`)
///    - walk cwd / exe / `CARGO_MANIFEST_DIR` for `deploy/agpk-catalog` + `deploy/agpk-samples`
///    - rewrite sample `local_path` URIs to absolute paths under the discovered samples dir
pub fn load_catalogs(agpk_root: &Path) -> Vec<AgpkCatalog> {
    let mut out = Vec::new();
    let mut catalog_d_count = 0usize;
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
                    catalog_d_count += 1;
                    push_catalog_unique(&mut out, c);
                }
            }
        }
    }
    // AGPK_CATALOG_PATHS=comma-separated local files (or file:// URIs)
    if let Ok(extra) = std::env::var("AGPK_CATALOG_PATHS") {
        for part in extra.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let path = strip_file_uri(part);
            if let Ok(c) = load_catalog_file(Path::new(&path)) {
                push_catalog_unique(&mut out, c);
            }
        }
    }
    // AGPK_CATALOG_URLS=comma-separated HTTPS catalog JSON endpoints
    if let Ok(urls) = std::env::var("AGPK_CATALOG_URLS") {
        for part in urls.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            match fetch_catalog_url(part) {
                Ok(c) => push_catalog_unique(&mut out, c),
                Err(e) => {
                    tracing::warn!(url = part, error = %e, "AGPK catalog URL load failed");
                }
            }
        }
    }
    // When catalog.d is empty, auto-discover deploy tree / AGPK_SAMPLES_DIR for local demos.
    if catalog_d_count == 0 {
        for c in discover_default_catalogs() {
            push_catalog_unique(&mut out, c);
        }
    }
    out
}

fn push_catalog_unique(out: &mut Vec<AgpkCatalog>, cat: AgpkCatalog) {
    if out.iter().any(|c| c.catalog_id == cat.catalog_id) {
        return;
    }
    out.push(cat);
}

/// Discover official/sample catalogs when `$AGENTX_HOME/agpk/catalog.d` is empty.
///
/// Search order:
/// 1. `AGPK_SAMPLES_DIR` (sibling `../agpk-catalog` or synthesize from sample dirs)
/// 2. Ancestors of cwd, current exe, and compile-time `CARGO_MANIFEST_DIR` workspace root
///    looking for `deploy/agpk-catalog/*.json` + `deploy/agpk-samples`
pub fn discover_default_catalogs() -> Vec<AgpkCatalog> {
    // Prefer explicit samples dir (dev-smoke / CI).
    if let Ok(samples) = std::env::var("AGPK_SAMPLES_DIR") {
        let samples = PathBuf::from(samples.trim());
        if samples.is_dir() {
            if let Some(cats) = load_catalogs_near_samples(&samples) {
                return cats;
            }
        }
    }

    for root in discovery_search_roots() {
        let catalog_dir = root.join("deploy").join("agpk-catalog");
        let samples_dir = root.join("deploy").join("agpk-samples");
        if catalog_dir.is_dir() {
            let cats = load_catalog_dir_rewriting(&catalog_dir, samples_dir_if_present(&samples_dir));
            if !cats.is_empty() {
                return cats;
            }
        }
        // Also accept root already pointing at deploy/
        let alt_cat = root.join("agpk-catalog");
        let alt_samples = root.join("agpk-samples");
        if alt_cat.is_dir() {
            let cats = load_catalog_dir_rewriting(&alt_cat, samples_dir_if_present(&alt_samples));
            if !cats.is_empty() {
                return cats;
            }
        }
    }

    // Last resort: walk roots and synthesize from samples only.
    for root in discovery_search_roots() {
        let samples = root.join("deploy").join("agpk-samples");
        if samples.is_dir() {
            if let Some(cat) = synthesize_catalog_from_samples(&samples) {
                return vec![cat];
            }
        }
    }
    Vec::new()
}

fn samples_dir_if_present(p: &Path) -> Option<&Path> {
    if p.is_dir() {
        Some(p)
    } else {
        None
    }
}

fn load_catalogs_near_samples(samples: &Path) -> Option<Vec<AgpkCatalog>> {
    // Sibling: .../agpk-samples + .../agpk-catalog
    if let Some(parent) = samples.parent() {
        let cat_dir = parent.join("agpk-catalog");
        if cat_dir.is_dir() {
            let cats = load_catalog_dir_rewriting(&cat_dir, Some(samples));
            if !cats.is_empty() {
                return Some(cats);
            }
        }
        // Parent is deploy/; grandparent has deploy/agpk-catalog
        let deploy_cat = parent.join("agpk-catalog");
        if !deploy_cat.is_dir() {
            let via_deploy = parent
                .parent()
                .map(|r| r.join("deploy").join("agpk-catalog"))
                .unwrap_or_default();
            if via_deploy.is_dir() {
                let cats = load_catalog_dir_rewriting(&via_deploy, Some(samples));
                if !cats.is_empty() {
                    return Some(cats);
                }
            }
        }
    }
    synthesize_catalog_from_samples(samples).map(|c| vec![c])
}

fn discovery_search_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();

    if let Ok(cwd) = std::env::current_dir() {
        for a in cwd.ancestors() {
            roots.push(a.to_path_buf());
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for a in dir.ancestors() {
                roots.push(a.to_path_buf());
            }
            // cargo target/{debug,release} → walk further for repo root
            // also check sibling of target: ../../../deploy
        }
    }

    if let Some(manifest) = option_env!("CARGO_MANIFEST_DIR") {
        let p = PathBuf::from(manifest);
        roots.push(p.clone());
        // crates/product-agentx → workspace root
        if let Some(crates) = p.parent() {
            roots.push(crates.to_path_buf());
            if let Some(ws) = crates.parent() {
                roots.push(ws.to_path_buf());
            }
        }
    }

    // Dedup while preserving order
    let mut seen = std::collections::HashSet::new();
    roots.retain(|r| seen.insert(r.clone()));
    roots
}

fn load_catalog_dir_rewriting(
    catalog_dir: &Path,
    samples_dir: Option<&Path>,
) -> Vec<AgpkCatalog> {
    let mut out = Vec::new();
    let rd = match fs::read_dir(catalog_dir) {
        Ok(rd) => rd,
        Err(_) => return out,
    };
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
        if let Ok(mut c) = load_catalog_file(&p) {
            if let Some(samples) = samples_dir {
                c = rewrite_sample_uris(c, samples);
            }
            push_catalog_unique(&mut out, c);
        }
    }
    out
}

/// Rewrite `local_path` / `inline_dir` artifact URIs to absolute dirs under `samples_dir`
/// when the package id (or URI basename) matches a sample package directory.
pub fn rewrite_sample_uris(mut cat: AgpkCatalog, samples_dir: &Path) -> AgpkCatalog {
    for pkg in &mut cat.packages {
        let kind = pkg.artifact.kind.as_str();
        if kind != "local_path" && kind != "inline_dir" {
            continue;
        }
        // Prefer package_id subdirectory under samples.
        let by_id = samples_dir.join(&pkg.package_id);
        if by_id.is_dir() && by_id.join("agpk.json").is_file() {
            pkg.artifact.uri = by_id.to_string_lossy().into_owned();
            continue;
        }
        // Basename of configured uri (e.g. /opt/agentx/agpk/samples/demo.unsigned)
        let uri_path = PathBuf::from(strip_file_uri(&pkg.artifact.uri));
        if let Some(name) = uri_path.file_name() {
            let by_name = samples_dir.join(name);
            if by_name.is_dir() && by_name.join("agpk.json").is_file() {
                pkg.artifact.uri = by_name.to_string_lossy().into_owned();
                continue;
            }
        }
        // Absolute path already valid — keep
        if uri_path.is_dir() && uri_path.join("agpk.json").is_file() {
            pkg.artifact.uri = uri_path.to_string_lossy().into_owned();
        }
    }
    cat
}

/// Build a synthetic official catalog by scanning sample package directories.
pub fn synthesize_catalog_from_samples(samples_dir: &Path) -> Option<AgpkCatalog> {
    let rd = fs::read_dir(samples_dir).ok()?;
    let mut packages = Vec::new();
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join("agpk.json").is_file())
        .collect();
    dirs.sort();
    for dir in dirs {
        let raw = match fs::read_to_string(dir.join("agpk.json")) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let v: serde_json::Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let package_id = v
            .get("id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if package_id.is_empty() {
            continue;
        }
        let name = v
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or(&package_id)
            .to_string();
        let version = v
            .get("version")
            .and_then(|x| x.as_str())
            .unwrap_or("0.0.0")
            .to_string();
        let ahcp_signed = v
            .get("ahcp")
            .and_then(|a| a.get("signed"))
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        let ahcp_badge = v
            .get("ahcp")
            .and_then(|a| a.get("badge"))
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        let summary = v
            .get("description")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        let os = v
            .get("os")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| e.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let arch = v
            .get("arch")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| e.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let vendor = v.get("vendor").and_then(|vv| {
            let n = vv.get("name").and_then(|x| x.as_str())?;
            Some(super::types::AgpkVendor {
                name: n.to_string(),
                url: vv
                    .get("url")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
            })
        });
        packages.push(CatalogPackage {
            package_id,
            name,
            version,
            summary,
            ahcp_signed,
            ahcp_badge,
            os,
            arch,
            artifact: super::types::CatalogArtifact {
                kind: "local_path".into(),
                uri: dir.to_string_lossy().into_owned(),
                sha256: None,
                size_bytes: None,
            },
            vendor,
        });
    }
    if packages.is_empty() {
        return None;
    }
    Some(AgpkCatalog {
        schema: "agpk.catalog.v1".into(),
        catalog_id: "official".into(),
        updated_at: None,
        packages,
    })
}

pub fn load_catalog_file(path: &Path) -> Result<AgpkCatalog, AgpkError> {
    let raw = fs::read_to_string(path).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::Io,
            format!("read catalog {}: {e}", path.display()),
        )
    })?;
    parse_catalog_json(&raw, &path.display().to_string())
}

fn parse_catalog_json(raw: &str, label: &str) -> Result<AgpkCatalog, AgpkError> {
    serde_json::from_str(raw).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::InvalidPackage,
            format!("parse catalog {label}: {e}"),
        )
    })
}

/// Fetch catalog document over HTTPS (TLS via rustls). Only `https://` allowed.
pub fn fetch_catalog_url(url: &str) -> Result<AgpkCatalog, AgpkError> {
    if !url.starts_with("https://") {
        return Err(AgpkError::new(
            AgpkErrorCode::SourceUnsupported,
            format!("catalog URL must be https:// (got {url})"),
        ));
    }
    let client = http_client()?;
    let resp = client.get(url).send().map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::DownloadFailed,
            format!("catalog GET {url}: {e}"),
        )
    })?;
    if !resp.status().is_success() {
        return Err(AgpkError::new(
            AgpkErrorCode::DownloadFailed,
            format!("catalog GET {url}: HTTP {}", resp.status()),
        ));
    }
    let body = resp.text().map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::DownloadFailed,
            format!("catalog read body {url}: {e}"),
        )
    })?;
    parse_catalog_json(&body, url)
}

fn http_client() -> Result<reqwest::blocking::Client, AgpkError> {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()
        .map_err(|e| {
            AgpkError::new(
                AgpkErrorCode::DownloadFailed,
                format!("http client: {e}"),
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
/// - share:agpk/<registration_id>@<version>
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
    /// share software-source registration (metadata discovery; download still local HTTPS)
    Share {
        registration_id: String,
        version: Option<String>,
    },
}

pub fn parse_source_ref(input: &str) -> SourceRef {
    let s = input.trim();
    if let Some(rest) = s.strip_prefix("path:") {
        return SourceRef::Path(PathBuf::from(rest));
    }
    if let Some(rest) = s.strip_prefix("share:") {
        // agpk/<registration_id>@<version>  or  <registration_id>@<version>
        let rest = rest.strip_prefix("agpk/").unwrap_or(rest);
        let (registration_id, version) = split_id_ver(rest);
        return SourceRef::Share {
            registration_id,
            version,
        };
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

/// Resolve SourceRef to a local package directory (materialize catalog artifacts).
pub fn materialize_package_dir(
    agpk_root: &Path,
    catalogs: &[AgpkCatalog],
    source: &SourceRef,
) -> Result<PathBuf, AgpkError> {
    match source {
        SourceRef::Path(p) => {
            if p.is_dir() {
                Ok(p.clone())
            } else if p.is_file() {
                // Allow install of a local tarball by path
                materialize_tarball_path(agpk_root, p, None)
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
            if let Some((_cat, pkg)) = found {
                return materialize_catalog_artifact(agpk_root, pkg);
            }
            // Same catalog truth as list-options: fall back to share live sources by package_id
            let src = find_share_source(package_id, version.as_deref())?.ok_or_else(|| {
                AgpkError::new(
                    AgpkErrorCode::NotFound,
                    format!(
                        "package not in catalog or share live index: {package_id}{}",
                        version
                            .as_ref()
                            .map(|v| format!("@{v}"))
                            .unwrap_or_default()
                    ),
                )
            })?;
            let pkg = catalog_package_from_share(&src);
            materialize_catalog_artifact(agpk_root, &pkg)
        }
        SourceRef::Share {
            registration_id,
            version,
        } => {
            // Prefer GET by registration_id; else list match (package_id or registration_id)
            let src = match fetch_share_source(registration_id) {
                Ok(s) => s,
                Err(e) if matches!(e.code(), AgpkErrorCode::NotFound) => {
                    find_share_source(registration_id, version.as_deref())?.ok_or(e)?
                }
                Err(e) => return Err(e),
            };
            if let Some(v) = version {
                if src.version != *v {
                    return Err(AgpkError::new(
                        AgpkErrorCode::NotFound,
                        format!(
                            "share source {registration_id} version mismatch: have {}, want {v}",
                            src.version
                        ),
                    ));
                }
            }
            let pkg = catalog_package_from_share(&src);
            materialize_catalog_artifact(agpk_root, &pkg)
        }
    }
}

/// Share software-source row (public GET fields).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ShareAgpkSource {
    pub registration_id: String,
    pub package_id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub summary: String,
    pub vendor_name: String,
    pub download_uri: String,
    pub sha256: String,
    #[serde(default)]
    pub os: Vec<String>,
    #[serde(default)]
    pub arch: Vec<String>,
    #[serde(default)]
    pub ahcp_signed: bool,
    #[serde(default)]
    pub provider_trust: Option<String>,
    #[serde(default)]
    pub risk_flag: Option<String>,
    #[serde(default)]
    pub scan_summary: Option<String>,
    #[serde(default)]
    pub registration_channel: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
}

/// 操作系统默认公网 AGPK 软件源发现地址（AgentOS X 出厂默认 · 可被 env 覆盖）。
pub const DEFAULT_AGPK_SHARE_SOURCES_URL: &str =
    "https://api.agentnet.ink/share/v1/agpk/sources";

/// Resolve list URL: env `AGPK_SHARE_SOURCES_URL` 优先，否则出厂默认。
/// 设为空字符串可显式关闭 share 发现。
pub fn resolve_share_sources_list_url() -> Option<String> {
    match std::env::var("AGPK_SHARE_SOURCES_URL") {
        Ok(v) => {
            let t = v.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        }
        Err(_) => Some(DEFAULT_AGPK_SHARE_SOURCES_URL.to_string()),
    }
}

/// List discoverable share sources.
/// Default: [`DEFAULT_AGPK_SHARE_SOURCES_URL`]. Override with `AGPK_SHARE_SOURCES_URL`.
/// Failures return empty (caller continues with local catalogs).
pub fn fetch_share_sources_list() -> Vec<ShareAgpkSource> {
    match fetch_share_sources_list_strict() {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "share AGPK sources list failed");
            Vec::new()
        }
    }
}

/// Strict share list (network/parse errors surface — used by plan/install).
pub fn fetch_share_sources_list_strict() -> Result<Vec<ShareAgpkSource>, AgpkError> {
    let Some(url) = resolve_share_sources_list_url() else {
        return Err(AgpkError::new(
            AgpkErrorCode::SourceUnsupported,
            "share discovery disabled (AGPK_SHARE_SOURCES_URL empty)",
        ));
    };
    if !url.starts_with("https://") {
        return Err(AgpkError::new(
            AgpkErrorCode::SourceUnsupported,
            format!("AGPK share sources URL must be https://: {url}"),
        ));
    }
    fetch_share_sources_url(&url)
}

/// Load `/etc/agentx/sources.env` and `$AGENTX_HOME/../sources.env` into process env
/// **only for keys not already set** (出厂默认 + 不覆盖用户显式 export)。
pub fn apply_agentx_sources_env() {
    let mut candidates: Vec<PathBuf> = vec![PathBuf::from("/etc/agentx/sources.env")];
    if let Ok(home) = std::env::var("AGENTX_HOME") {
        let home = PathBuf::from(home);
        candidates.push(home.join("sources.env"));
        if let Some(parent) = home.parent() {
            candidates.push(parent.join("etc/agentx/sources.env"));
        }
    }
    // bake-time product path sometimes copied beside home
    candidates.push(PathBuf::from("/etc/agentx/sources.env"));
    for path in candidates {
        if !path.is_file() {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        for line in raw.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let k = k.trim();
            if k.is_empty() {
                continue;
            }
            // only product discovery / AGPK related
            if !(k.starts_with("AGPK_")
                || k.starts_with("AGENTOS_")
                || k.starts_with("AGENTX_")
                || k == "AX_DELIVERY_URL")
            {
                continue;
            }
            if std::env::var_os(k).is_some() {
                continue;
            }
            let v = v.trim().trim_matches('"').trim_matches('\'');
            // SAFETY: process-local config load before AGPK ops; keys are from trusted host files.
            std::env::set_var(k, v);
        }
        tracing::debug!(path = %path.display(), "applied agentx sources.env (missing keys only)");
    }
}

/// Find a share source by `package_id` or `registration_id` (+ optional version).
/// Uses list endpoint as **same catalog truth** as `list-options`.
pub fn find_share_source(
    package_or_registration_id: &str,
    version: Option<&str>,
) -> Result<Option<ShareAgpkSource>, AgpkError> {
    let id = package_or_registration_id.trim();
    if id.is_empty() {
        return Ok(None);
    }
    // Direct GET when registration_id form
    if id.starts_with("agpk_src_") {
        match fetch_share_source(id) {
            Ok(src) => {
                if version.map(|v| v == src.version.as_str()).unwrap_or(true) {
                    return Ok(Some(src));
                }
            }
            Err(e) => {
                // fall through to list if GET 404; re-raise network-ish
                if !matches!(e.code(), AgpkErrorCode::NotFound) {
                    return Err(e);
                }
            }
        }
    }
    let list = fetch_share_sources_list_strict()?;
    let mut matches: Vec<ShareAgpkSource> = list
        .into_iter()
        .filter(|s| s.package_id == id || s.registration_id == id)
        .collect();
    if let Some(v) = version {
        matches.retain(|s| s.version == v);
    }
    // Prefer healthy/degraded over unknown
    matches.sort_by_key(|s| match s.status.as_deref() {
        Some("healthy") => 0,
        Some("degraded") => 1,
        _ => 2,
    });
    Ok(matches.into_iter().next())
}

/// Build synthetic CatalogPackage from share row (install materialize path).
pub fn catalog_package_from_share(src: &ShareAgpkSource) -> CatalogPackage {
    CatalogPackage {
        package_id: src.package_id.clone(),
        name: src.name.clone(),
        version: src.version.clone(),
        summary: if src.summary.is_empty() {
            None
        } else {
            Some(src.summary.clone())
        },
        ahcp_signed: src.ahcp_signed,
        ahcp_badge: None,
        os: src.os.clone(),
        arch: src.arch.clone(),
        artifact: super::types::CatalogArtifact {
            kind: "dir_tarball".into(),
            uri: src.download_uri.clone(),
            sha256: if src.sha256.is_empty() {
                None
            } else {
                Some(src.sha256.clone())
            },
            size_bytes: None,
        },
        vendor: Some(super::types::AgpkVendor {
            name: src.vendor_name.clone(),
            url: None,
        }),
    }
}

fn fetch_share_sources_url(url: &str) -> Result<Vec<ShareAgpkSource>, AgpkError> {
    let client = http_client()?;
    let resp = client.get(url).send().map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::DownloadFailed,
            format!("share sources GET {url}: {e}"),
        )
    })?;
    if !resp.status().is_success() {
        return Err(AgpkError::new(
            AgpkErrorCode::DownloadFailed,
            format!("share sources GET {url}: HTTP {}", resp.status()),
        ));
    }
    let body: serde_json::Value = resp.json().map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::DownloadFailed,
            format!("share sources parse: {e}"),
        )
    })?;
    let arr = body
        .get("sources")
        .cloned()
        .unwrap_or_else(|| body.clone());
    let list: Vec<ShareAgpkSource> = serde_json::from_value(arr).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::InvalidPackage,
            format!("share sources schema: {e}"),
        )
    })?;
    Ok(list)
}

/// GET one source by id. Uses `AGPK_SHARE_SOURCE_GET_URL` template with `{id}` or
/// derives from `AGPK_SHARE_SOURCES_URL` by appending `/{id}`.
pub fn fetch_share_source(registration_id: &str) -> Result<ShareAgpkSource, AgpkError> {
    let url = if let Ok(tmpl) = std::env::var("AGPK_SHARE_SOURCE_GET_URL") {
        let t = tmpl.trim();
        if t.is_empty() {
            return Err(AgpkError::new(
                AgpkErrorCode::SourceUnsupported,
                "AGPK_SHARE_SOURCE_GET_URL empty",
            ));
        }
        t.replace("{id}", registration_id)
    } else if let Some(list_url) = resolve_share_sources_list_url() {
        let base = list_url.trim_end_matches('/');
        // list URL ends with /sources → /sources/:id
        format!("{base}/{registration_id}")
    } else {
        return Err(AgpkError::new(
            AgpkErrorCode::SourceUnsupported,
            "share discovery disabled (AGPK_SHARE_SOURCES_URL empty)",
        ));
    };
    if !url.starts_with("https://") {
        return Err(AgpkError::new(
            AgpkErrorCode::SourceUnsupported,
            "share source GET must be https://",
        ));
    }
    let client = http_client()?;
    let resp = client.get(&url).send().map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::DownloadFailed,
            format!("share source GET {url}: {e}"),
        )
    })?;
    if !resp.status().is_success() {
        return Err(AgpkError::new(
            AgpkErrorCode::NotFound,
            format!("share source {registration_id}: HTTP {}", resp.status()),
        ));
    }
    let body: serde_json::Value = resp.json().map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::DownloadFailed,
            format!("share source parse: {e}"),
        )
    })?;
    let src_val = body.get("source").cloned().unwrap_or(body);
    serde_json::from_value(src_val).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::InvalidPackage,
            format!("share source schema: {e}"),
        )
    })
}

pub fn share_source_ref(registration_id: &str, version: &str) -> String {
    format!("share:agpk/{registration_id}@{version}")
}

fn materialize_catalog_artifact(
    agpk_root: &Path,
    pkg: &CatalogPackage,
) -> Result<PathBuf, AgpkError> {
    match pkg.artifact.kind.as_str() {
        "local_path" | "inline_dir" => {
            let p = PathBuf::from(&pkg.artifact.uri);
            if p.is_dir() {
                return Ok(p);
            }
            let alt = agpk_root.join(&pkg.artifact.uri);
            if alt.is_dir() {
                return Ok(alt);
            }
            // file:// on local_path
            if let Some(path) = strip_file_uri_opt(&pkg.artifact.uri) {
                let p = PathBuf::from(path);
                if p.is_dir() {
                    return Ok(p);
                }
            }
            Err(AgpkError::new(
                AgpkErrorCode::NotFound,
                format!("catalog local_path missing: {}", pkg.artifact.uri),
            ))
        }
        "dir_tarball" => materialize_dir_tarball(agpk_root, pkg),
        other => Err(AgpkError::new(
            AgpkErrorCode::SourceUnsupported,
            format!("unknown artifact kind: {other}"),
        )),
    }
}

fn materialize_dir_tarball(
    agpk_root: &Path,
    pkg: &CatalogPackage,
) -> Result<PathBuf, AgpkError> {
    let uri = pkg.artifact.uri.trim();
    let expect_sha = pkg.artifact.sha256.as_deref();

    // file:// URI
    if let Some(path) = strip_file_uri_opt(uri) {
        return materialize_tarball_path(agpk_root, Path::new(path), expect_sha);
    }

    // plain local file or directory
    let local = Path::new(uri);
    if local.is_dir() {
        return Ok(local.to_path_buf());
    }
    if local.is_file() {
        return materialize_tarball_path(agpk_root, local, expect_sha);
    }

    // HTTPS download
    if uri.starts_with("https://") {
        return download_and_extract(agpk_root, uri, expect_sha);
    }
    if uri.starts_with("http://") {
        return Err(AgpkError::new(
            AgpkErrorCode::SourceUnsupported,
            format!("http:// not allowed for artifacts (use https://): {uri}"),
        ));
    }

    Err(AgpkError::new(
        AgpkErrorCode::DownloadFailed,
        format!("catalog artifact URI not reachable: {uri}"),
    ))
}

/// Materialize a local archive (or bare package dir) into cache, verify sha256.
fn materialize_tarball_path(
    agpk_root: &Path,
    path: &Path,
    expect_sha: Option<&str>,
) -> Result<PathBuf, AgpkError> {
    if path.is_dir() {
        return Ok(path.to_path_buf());
    }
    if !path.is_file() {
        return Err(AgpkError::new(
            AgpkErrorCode::NotFound,
            format!("artifact path not found: {}", path.display()),
        ));
    }
    let bytes = fs::read(path).map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::Io,
            format!("read artifact {}: {e}", path.display()),
        )
    })?;
    let digest = sha256_hex(&bytes);
    if let Some(exp) = expect_sha {
        let exp = normalize_sha(exp);
        if exp != digest {
            return Err(AgpkError::new(
                AgpkErrorCode::VerifyFailed,
                format!("artifact sha256 mismatch: expected {exp}, got {digest}"),
            ));
        }
    }
    extract_bytes_to_cache(agpk_root, &bytes, &digest)
}

fn download_and_extract(
    agpk_root: &Path,
    url: &str,
    expect_sha: Option<&str>,
) -> Result<PathBuf, AgpkError> {
    // If we already have a verified extract for this sha, reuse it.
    if let Some(exp) = expect_sha {
        let digest = normalize_sha(exp);
        if let Some(root) = cached_package_root(agpk_root, &digest) {
            return Ok(root);
        }
    }

    let client = http_client()?;
    let resp = client.get(url).send().map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::DownloadFailed,
            format!("download {url}: {e}"),
        )
    })?;
    if !resp.status().is_success() {
        return Err(AgpkError::new(
            AgpkErrorCode::DownloadFailed,
            format!("download {url}: HTTP {}", resp.status()),
        ));
    }
    let bytes = resp.bytes().map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::DownloadFailed,
            format!("download body {url}: {e}"),
        )
    })?;
    let digest = sha256_hex(&bytes);
    if let Some(exp) = expect_sha {
        let exp = normalize_sha(exp);
        if exp != digest {
            return Err(AgpkError::new(
                AgpkErrorCode::VerifyFailed,
                format!("download sha256 mismatch for {url}: expected {exp}, got {digest}"),
            ));
        }
    }
    // Persist blob + extract
    let cache_dir = downloads_dir(agpk_root).join(&digest);
    fs::create_dir_all(&cache_dir).map_err(|e| {
        AgpkError::new(AgpkErrorCode::Io, format!("mkdir download cache: {e}"))
    })?;
    let blob_path = cache_dir.join("artifact.bin");
    if !blob_path.exists() {
        let mut f = File::create(&blob_path).map_err(|e| {
            AgpkError::new(AgpkErrorCode::Io, format!("write download blob: {e}"))
        })?;
        f.write_all(&bytes).map_err(|e| {
            AgpkError::new(AgpkErrorCode::Io, format!("write download blob: {e}"))
        })?;
    }
    extract_bytes_to_cache(agpk_root, &bytes, &digest)
}

fn extract_bytes_to_cache(
    agpk_root: &Path,
    bytes: &[u8],
    digest: &str,
) -> Result<PathBuf, AgpkError> {
    if let Some(root) = cached_package_root(agpk_root, digest) {
        return Ok(root);
    }
    let cache_dir = downloads_dir(agpk_root).join(digest);
    fs::create_dir_all(&cache_dir).map_err(|e| {
        AgpkError::new(AgpkErrorCode::Io, format!("mkdir download cache: {e}"))
    })?;
    let extract_dir = cache_dir.join("extract");
    if extract_dir.exists() {
        let _ = fs::remove_dir_all(&extract_dir);
    }
    fs::create_dir_all(&extract_dir).map_err(|e| {
        AgpkError::new(AgpkErrorCode::Io, format!("mkdir extract: {e}"))
    })?;

    // Detect gzip (1f 8b) vs plain tar
    let is_gzip = bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b;
    let extract_result = if is_gzip {
        let dec = GzDecoder::new(bytes);
        extract_tar(dec, &extract_dir)
    } else {
        extract_tar(std::io::Cursor::new(bytes), &extract_dir)
    };
    extract_result.map_err(|e| {
        AgpkError::new(
            AgpkErrorCode::InvalidPackage,
            format!("extract tarball (sha256={digest}): {e}"),
        )
    })?;

    let root = find_package_root(&extract_dir)?;
    // Marker so future materialize skips re-extract
    let _ = fs::write(cache_dir.join("READY"), root.to_string_lossy().as_bytes());
    Ok(root)
}

fn extract_tar<R: Read>(reader: R, dest: &Path) -> io::Result<()> {
    let mut archive = tar::Archive::new(reader);
    archive.unpack(dest)?;
    Ok(())
}

fn cached_package_root(agpk_root: &Path, digest: &str) -> Option<PathBuf> {
    let cache_dir = downloads_dir(agpk_root).join(digest);
    let ready = cache_dir.join("READY");
    if ready.is_file() {
        if let Ok(p) = fs::read_to_string(&ready) {
            let p = PathBuf::from(p.trim());
            if p.join("agpk.json").is_file() {
                return Some(p);
            }
        }
    }
    let extract_dir = cache_dir.join("extract");
    if extract_dir.is_dir() {
        if let Ok(root) = find_package_root(&extract_dir) {
            return Some(root);
        }
    }
    None
}

/// Locate directory containing `agpk.json` under an extract tree.
fn find_package_root(dir: &Path) -> Result<PathBuf, AgpkError> {
    if dir.join("agpk.json").is_file() {
        return Ok(dir.to_path_buf());
    }
    let rd = fs::read_dir(dir).map_err(|e| {
        AgpkError::new(AgpkErrorCode::Io, format!("read extract dir: {e}"))
    })?;
    let mut candidates = Vec::new();
    for ent in rd.flatten() {
        let p = ent.path();
        if p.is_dir() && p.join("agpk.json").is_file() {
            candidates.push(p);
        }
    }
    if candidates.len() == 1 {
        return Ok(candidates.remove(0));
    }
    if candidates.is_empty() {
        return Err(AgpkError::new(
            AgpkErrorCode::InvalidPackage,
            format!(
                "extracted archive has no agpk.json under {}",
                dir.display()
            ),
        ));
    }
    // Prefer first sorted
    candidates.sort();
    Ok(candidates.remove(0))
}

fn downloads_dir(agpk_root: &Path) -> PathBuf {
    agpk_root.join("cache").join("downloads")
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn normalize_sha(s: &str) -> String {
    s.trim()
        .trim_start_matches("sha256:")
        .trim_start_matches("SHA256:")
        .to_ascii_lowercase()
}

fn strip_file_uri(s: &str) -> String {
    strip_file_uri_opt(s).unwrap_or(s).to_string()
}

fn strip_file_uri_opt(s: &str) -> Option<&str> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("file://") {
        // file:///abs/path → /abs/path ; file://localhost/abs → handle simply
        if rest.starts_with('/') {
            return Some(rest);
        }
        if let Some(path) = rest.strip_prefix("localhost") {
            return Some(path);
        }
        return Some(rest);
    }
    None
}

pub fn source_ref_string(catalog_id: &str, package_id: &str, version: &str) -> String {
    format!("catalog:{catalog_id}/{package_id}@{version}")
}

/// Compute sha256 hex of a file (helper for tests / tooling).
pub fn file_sha256_hex(path: &Path) -> Result<String, AgpkError> {
    let mut f = File::open(path).map_err(|e| {
        AgpkError::new(AgpkErrorCode::Io, format!("open {}: {e}", path.display()))
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| {
            AgpkError::new(AgpkErrorCode::Io, format!("read {}: {e}", path.display()))
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::pack::scaffold_sample;
    use super::super::types::{CatalogArtifact, CatalogPackage, AgpkCatalog};
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::process::Command;
    use std::sync::{Mutex, OnceLock};
    use tempfile::tempdir;

    /// Serialize tests that mutate process-global env vars.
    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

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
        match parse_source_ref("share:agpk/agpk_src_abc@1.2.3") {
            SourceRef::Share {
                registration_id,
                version,
            } => {
                assert_eq!(registration_id, "agpk_src_abc");
                assert_eq!(version.as_deref(), Some("1.2.3"));
            }
            _ => panic!("expected Share ref"),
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

    fn pack_sample_tar_gz(pkg_dir: &Path, out_tar: &Path) -> String {
        // Create tar.gz of the package directory contents under a top-level name.
        let parent = pkg_dir.parent().unwrap();
        let name = pkg_dir.file_name().unwrap().to_string_lossy();
        // Use system tar for deterministic layout when available; fall back to rust tar.
        let status = Command::new("tar")
            .args([
                "-czf",
                out_tar.to_str().unwrap(),
                "-C",
                parent.to_str().unwrap(),
                name.as_ref(),
            ])
            .status();
        if status.map(|s| s.success()).unwrap_or(false) {
            return file_sha256_hex(out_tar).unwrap();
        }
        // Rust fallback
        let f = File::create(out_tar).unwrap();
        let enc = GzEncoder::new(f, Compression::default());
        let mut builder = tar::Builder::new(enc);
        builder
            .append_dir_all(name.as_ref(), pkg_dir)
            .unwrap();
        builder.finish().unwrap();
        file_sha256_hex(out_tar).unwrap()
    }

    #[test]
    fn materialize_file_uri_tarball_with_sha256() {
        let dir = tempdir().unwrap();
        let agpk = dir.path().join("agpk");
        fs::create_dir_all(&agpk).unwrap();
        let pkg = dir.path().join("demo.unsigned");
        scaffold_sample(&pkg, "demo.unsigned", "Unsigned Demo", "1.0.0", false).unwrap();
        let tar_path = dir.path().join("demo.unsigned-1.0.0.tar.gz");
        let sha = pack_sample_tar_gz(&pkg, &tar_path);

        let cat = AgpkCatalog {
            schema: "agpk.catalog.v1".into(),
            catalog_id: "local".into(),
            updated_at: None,
            packages: vec![CatalogPackage {
                package_id: "demo.unsigned".into(),
                name: "Unsigned Demo".into(),
                version: "1.0.0".into(),
                summary: Some("tarball".into()),
                ahcp_signed: false,
                ahcp_badge: Some("none".into()),
                os: vec![],
                arch: vec![],
                artifact: CatalogArtifact {
                    kind: "dir_tarball".into(),
                    uri: format!("file://{}", tar_path.display()),
                    sha256: Some(sha.clone()),
                    size_bytes: None,
                },
                vendor: None,
            }],
        };
        let refer = parse_source_ref("catalog:local/demo.unsigned@1.0.0");
        let out = materialize_package_dir(&agpk, &[cat], &refer).unwrap();
        assert!(out.join("agpk.json").is_file());
        // cache hit
        let out2 = materialize_package_dir(
            &agpk,
            &[AgpkCatalog {
                schema: "agpk.catalog.v1".into(),
                catalog_id: "local".into(),
                updated_at: None,
                packages: vec![CatalogPackage {
                    package_id: "demo.unsigned".into(),
                    name: "Unsigned Demo".into(),
                    version: "1.0.0".into(),
                    summary: None,
                    ahcp_signed: false,
                    ahcp_badge: None,
                    os: vec![],
                    arch: vec![],
                    artifact: CatalogArtifact {
                        kind: "dir_tarball".into(),
                        uri: format!("file://{}", tar_path.display()),
                        sha256: Some(sha),
                        size_bytes: None,
                    },
                    vendor: None,
                }],
            }],
            &refer,
        )
        .unwrap();
        assert_eq!(out, out2);
    }

    #[test]
    fn materialize_rejects_sha256_mismatch() {
        let dir = tempdir().unwrap();
        let agpk = dir.path().join("agpk");
        fs::create_dir_all(&agpk).unwrap();
        let pkg = dir.path().join("demo.unsigned");
        scaffold_sample(&pkg, "demo.unsigned", "U", "1.0.0", false).unwrap();
        let tar_path = dir.path().join("x.tar.gz");
        let _sha = pack_sample_tar_gz(&pkg, &tar_path);
        let cat = AgpkCatalog {
            schema: "agpk.catalog.v1".into(),
            catalog_id: "local".into(),
            updated_at: None,
            packages: vec![CatalogPackage {
                package_id: "demo.unsigned".into(),
                name: "U".into(),
                version: "1.0.0".into(),
                summary: None,
                ahcp_signed: false,
                ahcp_badge: None,
                os: vec![],
                arch: vec![],
                artifact: CatalogArtifact {
                    kind: "dir_tarball".into(),
                    uri: tar_path.display().to_string(),
                    sha256: Some("0".repeat(64)),
                    size_bytes: None,
                },
                vendor: None,
            }],
        };
        let err = materialize_package_dir(
            &agpk,
            &[cat],
            &parse_source_ref("demo.unsigned@1.0.0"),
        )
        .unwrap_err();
        assert_eq!(err.code(), &AgpkErrorCode::VerifyFailed);
    }

    #[test]
    fn materialize_local_path_dir() {
        let dir = tempdir().unwrap();
        let agpk = dir.path().join("agpk");
        let pkg = dir.path().join("pkg");
        scaffold_sample(&pkg, "demo.signed", "S", "1.0.0", true).unwrap();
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
                    uri: pkg.display().to_string(),
                    sha256: None,
                    size_bytes: None,
                },
                vendor: None,
            }],
        };
        let out = materialize_package_dir(
            &agpk,
            &[cat],
            &parse_source_ref("catalog:official/demo.signed@1.0.0"),
        )
        .unwrap();
        assert_eq!(out, pkg);
    }

    #[test]
    fn strip_file_uri_works() {
        assert_eq!(
            strip_file_uri_opt("file:///tmp/a.tar.gz"),
            Some("/tmp/a.tar.gz")
        );
        assert_eq!(strip_file_uri_opt("https://x"), None);
    }

    #[test]
    fn https_catalog_url_rejected_for_http() {
        let err = fetch_catalog_url("http://example.com/catalog.json").unwrap_err();
        assert_eq!(err.code(), &AgpkErrorCode::SourceUnsupported);
    }

    #[test]
    fn rewrite_sample_uris_maps_opt_paths() {
        let dir = tempdir().unwrap();
        let samples = dir.path().join("samples");
        let pkg = samples.join("demo.unsigned");
        scaffold_sample(&pkg, "demo.unsigned", "U", "1.0.0", false).unwrap();
        let cat = AgpkCatalog {
            schema: "agpk.catalog.v1".into(),
            catalog_id: "official".into(),
            updated_at: None,
            packages: vec![CatalogPackage {
                package_id: "demo.unsigned".into(),
                name: "U".into(),
                version: "1.0.0".into(),
                summary: None,
                ahcp_signed: false,
                ahcp_badge: Some("none".into()),
                os: vec![],
                arch: vec![],
                artifact: CatalogArtifact {
                    kind: "local_path".into(),
                    uri: "/opt/agentx/agpk/samples/demo.unsigned".into(),
                    sha256: None,
                    size_bytes: None,
                },
                vendor: None,
            }],
        };
        let rewritten = rewrite_sample_uris(cat, &samples);
        assert_eq!(
            rewritten.packages[0].artifact.uri,
            pkg.to_string_lossy().as_ref()
        );
        assert!(Path::new(&rewritten.packages[0].artifact.uri).is_dir());
    }

    #[test]
    fn synthesize_catalog_from_samples_dir() {
        let dir = tempdir().unwrap();
        let samples = dir.path().join("samples");
        scaffold_sample(
            &samples.join("demo.unsigned"),
            "demo.unsigned",
            "Unsigned",
            "1.0.0",
            false,
        )
        .unwrap();
        scaffold_sample(
            &samples.join("demo.signed"),
            "demo.signed",
            "Signed",
            "1.0.0",
            true,
        )
        .unwrap();
        let cat = synthesize_catalog_from_samples(&samples).expect("catalog");
        assert_eq!(cat.catalog_id, "official");
        assert_eq!(cat.packages.len(), 2);
        assert!(cat
            .packages
            .iter()
            .any(|p| p.package_id == "demo.unsigned" && !p.ahcp_signed));
        assert!(cat
            .packages
            .iter()
            .any(|p| p.package_id == "demo.signed" && p.ahcp_signed));
    }

    #[test]
    fn load_catalogs_falls_back_via_agpk_samples_dir() {
        let _guard = env_lock();
        let dir = tempdir().unwrap();
        let deploy = dir.path().join("deploy");
        let samples = deploy.join("agpk-samples");
        let catalog_dir = deploy.join("agpk-catalog");
        fs::create_dir_all(&samples).unwrap();
        fs::create_dir_all(&catalog_dir).unwrap();
        let pkg = samples.join("demo.unsigned");
        scaffold_sample(&pkg, "demo.unsigned", "U", "1.0.0", false).unwrap();
        let official = serde_json::json!({
            "schema": "agpk.catalog.v1",
            "catalog_id": "official",
            "packages": [{
                "package_id": "demo.unsigned",
                "name": "U",
                "version": "1.0.0",
                "ahcp_signed": false,
                "ahcp_badge": "none",
                "os": [],
                "arch": [],
                "artifact": {
                    "kind": "local_path",
                    "uri": "/opt/agentx/agpk/samples/demo.unsigned"
                }
            }]
        });
        fs::write(
            catalog_dir.join("official.json"),
            serde_json::to_string_pretty(&official).unwrap(),
        )
        .unwrap();

        // Empty catalog.d under isolated agpk root
        let agpk = dir.path().join("home").join("agpk");
        fs::create_dir_all(agpk.join("catalog.d")).unwrap();

        // Isolate from real workspace env if set
        let prev_samples = std::env::var("AGPK_SAMPLES_DIR").ok();
        let prev_paths = std::env::var("AGPK_CATALOG_PATHS").ok();
        let prev_urls = std::env::var("AGPK_CATALOG_URLS").ok();
        std::env::set_var("AGPK_SAMPLES_DIR", &samples);
        std::env::remove_var("AGPK_CATALOG_PATHS");
        std::env::remove_var("AGPK_CATALOG_URLS");

        let cats = load_catalogs(&agpk);

        // restore env
        match prev_samples {
            Some(v) => std::env::set_var("AGPK_SAMPLES_DIR", v),
            None => std::env::remove_var("AGPK_SAMPLES_DIR"),
        }
        match prev_paths {
            Some(v) => std::env::set_var("AGPK_CATALOG_PATHS", v),
            None => std::env::remove_var("AGPK_CATALOG_PATHS"),
        }
        match prev_urls {
            Some(v) => std::env::set_var("AGPK_CATALOG_URLS", v),
            None => std::env::remove_var("AGPK_CATALOG_URLS"),
        }

        assert_eq!(cats.len(), 1);
        assert_eq!(cats[0].catalog_id, "official");
        assert_eq!(cats[0].packages[0].artifact.uri, pkg.to_string_lossy());
        // materialize must succeed with rewritten path
        let out = materialize_package_dir(
            &agpk,
            &cats,
            &parse_source_ref("demo.unsigned"),
        )
        .unwrap();
        assert_eq!(out, pkg);
    }

    #[test]
    fn catalog_d_present_skips_default_discovery() {
        let _guard = env_lock();
        let dir = tempdir().unwrap();
        let samples = dir.path().join("samples");
        scaffold_sample(
            &samples.join("demo.unsigned"),
            "demo.unsigned",
            "U",
            "1.0.0",
            false,
        )
        .unwrap();
        let agpk = dir.path().join("agpk");
        let cat_d = agpk.join("catalog.d");
        fs::create_dir_all(&cat_d).unwrap();
        // Seed a *different* catalog only in catalog.d
        let other_pkg = dir.path().join("other");
        scaffold_sample(&other_pkg, "other.pkg", "Other", "2.0.0", true).unwrap();
        let catalog = serde_json::json!({
            "schema": "agpk.catalog.v1",
            "catalog_id": "local-only",
            "packages": [{
                "package_id": "other.pkg",
                "name": "Other",
                "version": "2.0.0",
                "ahcp_signed": true,
                "os": [],
                "arch": [],
                "artifact": { "kind": "local_path", "uri": other_pkg.to_string_lossy() }
            }]
        });
        fs::write(
            cat_d.join("local.json"),
            serde_json::to_string_pretty(&catalog).unwrap(),
        )
        .unwrap();

        let prev = std::env::var("AGPK_SAMPLES_DIR").ok();
        std::env::set_var("AGPK_SAMPLES_DIR", &samples);
        let cats = load_catalogs(&agpk);
        match prev {
            Some(v) => std::env::set_var("AGPK_SAMPLES_DIR", v),
            None => std::env::remove_var("AGPK_SAMPLES_DIR"),
        }

        assert_eq!(cats.len(), 1);
        assert_eq!(cats[0].catalog_id, "local-only");
        assert!(!cats[0]
            .packages
            .iter()
            .any(|p| p.package_id == "demo.unsigned"));
    }
}
