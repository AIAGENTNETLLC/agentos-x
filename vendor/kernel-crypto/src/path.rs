//! 派生路径 canonical 规范 + 解析。
//!
//! 格式：`anlt/v<schema>/<domain>/<purpose...>/<version>[/<scope>]`
//! - `anlt`：固定前缀。
//! - `v<schema>`：机制 schema 版本（当前 `v1`）。
//! - `<domain>`：信任域（identity / eos / human-oidc / office / instance / bus / mail / forge …）。
//! - 之后为 purpose / scope 段，且**至少含一个 `v<n>` 密钥版本段**（轮换 = bump）。
//! - 段字符集 `[a-z0-9-]+`（版本段 `v[0-9]+`）；段数 5..=8（兼容
//!   `anlt/v1/instance/<anchor>/hmac/v1`、`anlt/v1/mail/dkim/sign/v1/<域>` 等真实路径）。
//!
//! 路径串即 HKDF 的 `info`（域分隔）；`key_id` == canonical 路径串本身。

use thiserror::Error;

const PREFIX: &str = "anlt";
const MIN_SEGMENTS: usize = 5;
const MAX_SEGMENTS: usize = 8;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PathError {
    #[error("空路径")]
    Empty,
    #[error("段数 {0} 越界（须 5..=8）")]
    SegmentCount(usize),
    #[error("缺 anlt 前缀")]
    MissingPrefix,
    #[error("schema 段非法（须 v<digits>）：{0}")]
    BadSchema(String),
    #[error("段非法（须 [a-z0-9-]+ 非空）：{0}")]
    BadSegment(String),
    #[error("缺密钥版本段（domain 之后须含一个 v<digits>）")]
    MissingVersion,
}

/// 已校验的 canonical 派生路径。`as_str()` 即 `key_id`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivationPath {
    raw: String,
    segments: Vec<String>,
}

impl DerivationPath {
    /// canonical 路径串（== key_id，== HKDF info）。
    pub fn as_str(&self) -> &str {
        &self.raw
    }
    /// schema 版本段，如 `v1`。
    pub fn schema(&self) -> &str {
        &self.segments[1]
    }
    /// 信任域段，如 `identity`。
    pub fn domain(&self) -> &str {
        &self.segments[2]
    }
}

impl std::fmt::Display for DerivationPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.raw)
    }
}

fn is_segment(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_version(s: &str) -> bool {
    s.len() >= 2 && s.as_bytes()[0] == b'v' && s[1..].bytes().all(|b| b.is_ascii_digit())
}

/// 校验并解析派生路径为 [`DerivationPath`]。
pub fn parse_derivation_path(s: &str) -> Result<DerivationPath, PathError> {
    if s.is_empty() {
        return Err(PathError::Empty);
    }
    let segments: Vec<String> = s.split('/').map(|x| x.to_string()).collect();
    let n = segments.len();
    if !(MIN_SEGMENTS..=MAX_SEGMENTS).contains(&n) {
        return Err(PathError::SegmentCount(n));
    }
    if segments[0] != PREFIX {
        return Err(PathError::MissingPrefix);
    }
    if !is_version(&segments[1]) {
        return Err(PathError::BadSchema(segments[1].clone()));
    }
    for seg in &segments[2..] {
        if !is_segment(seg) {
            return Err(PathError::BadSegment(seg.clone()));
        }
    }
    // domain 之后（index 3..）须至少一个 v<n> 密钥版本段。
    if !segments[3..].iter().any(|s| is_version(s)) {
        return Err(PathError::MissingVersion);
    }
    Ok(DerivationPath { raw: s.to_string(), segments })
}

/// 仅校验（不持有结果）。
pub fn validate_derivation_path(s: &str) -> Result<(), PathError> {
    parse_derivation_path(s).map(|_| ())
}

/// 派生路径 → key_id（canonical 路径串）。
pub fn key_id_of(path: &DerivationPath) -> String {
    path.raw.clone()
}

/// key_id → 派生路径（key_id 即 canonical 路径串，做完整校验）。
pub fn parse_key_id(key_id: &str) -> Result<DerivationPath, PathError> {
    parse_derivation_path(key_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_real_paths() {
        for p in [
            "anlt/v1/identity/agin/sign/v1",
            "anlt/v1/eos/facts/sign/v1",
            "anlt/v1/human-oidc/sign/v1",
            "anlt/v1/office/license/sign/v3",
            "anlt/v1/office/codebook/ota/v1",
            "anlt/v1/instance/ab12cd/hmac/v1",
            "anlt/v1/mail/api-token/v1",
            "anlt/v1/mail/dkim/sign/v2/example-com",
        ] {
            assert!(parse_derivation_path(p).is_ok(), "应接受 {p}");
        }
    }

    #[test]
    fn key_id_roundtrip() {
        let s = "anlt/v1/identity/agin/sign/v1";
        let p = parse_derivation_path(s).unwrap();
        assert_eq!(key_id_of(&p), s);
        assert_eq!(parse_key_id(s).unwrap(), p);
        assert_eq!(p.schema(), "v1");
        assert_eq!(p.domain(), "identity");
    }

    #[test]
    fn rejects_bad() {
        assert_eq!(parse_derivation_path(""), Err(PathError::Empty));
        assert!(matches!(parse_derivation_path("foo/v1/a/b/v1"), Err(PathError::MissingPrefix)));
        assert!(matches!(parse_derivation_path("anlt/1/a/b/v1"), Err(PathError::BadSchema(_))));
        assert!(matches!(parse_derivation_path("anlt/v1/a/B/v1"), Err(PathError::BadSegment(_))));
        // 无版本段。
        assert!(matches!(parse_derivation_path("anlt/v1/identity/agin/sign"), Err(PathError::MissingVersion)));
        // 段数不足。
        assert!(matches!(parse_derivation_path("anlt/v1/a/v1"), Err(PathError::SegmentCount(4))));
        // 含非法上划线大写等已覆盖；含空段。
        assert!(matches!(parse_derivation_path("anlt/v1/identity//sign/v1"), Err(PathError::BadSegment(_))));
    }
}
