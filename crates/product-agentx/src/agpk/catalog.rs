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
    // AGPK_CATALOG_PATHS=comma-separated local files (or file:// URIs)
    if let Ok(extra) = std::env::var("AGPK_CATALOG_PATHS") {
        for part in extra.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let path = strip_file_uri(part);
            if let Ok(c) = load_catalog_file(Path::new(&path)) {
                out.push(c);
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
                Ok(c) => out.push(c),
                Err(e) => {
                    tracing::warn!(url = part, error = %e, "AGPK catalog URL load failed");
                }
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
            materialize_catalog_artifact(agpk_root, pkg)
        }
    }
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
    use tempfile::tempdir;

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
}
