//! WP3 anti-regression: AGIN 签发收归在 Root EOS, daemon 端 production code 不持 RSA 私钥。
//!
//! 现状(已 prod, commit ≤ 1a7f12d9):
//! - Root EOS `apps/root-control-plane-api/src/agentid/issue.rs` 是 AGIN 签发权威,
//!   持 master_key (`ROOT_AGENT_ID_SIGNING_KEY_PRIMARY`, PKCS#8/PKCS#1,
//!   prod fail-fast 拒 ephemeral);
//! - daemon `agent_id::self_register` POST `/api/v1/agent-identity/agent-id/issue` 申领;
//! - 验签端 `kernel-agentid::TrustedJwks` 从 Root JWKS 拉信任源,按 kid 验,不信 card 内嵌公钥
//!   (lead G2 防伪造自签)。
//!
//! 本测试 = anti-regression: 扫 daemon agent_id.rs 源文件,断言 RSA 私钥引用只出现在
//! `#[cfg(test)]` mod tests 区。任何人在 production code 区加 RsaPrivateKey 都会 fail。

use std::fs;

const DAEMON_AGENT_ID_RS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/agent_id.rs");

/// 简单 line-scan:找到 `#[cfg(test)]` 区起点(只看到第一个 mod tests 即认为后面都是测试),
/// 之前的行才是 production code。任何 production-code 行包含 RSA 私钥/签名相关符号 → fail。
#[test]
fn daemon_production_code_does_not_self_sign_agin() {
    let src = fs::read_to_string(DAEMON_AGENT_ID_RS).expect("read daemon agent_id.rs");
    let cutoff = production_code_cutoff(&src);

    // 仅扫 production code 段。
    let production = &src[..cutoff];

    // 禁字列表:任何这些符号出现在 daemon production code 中 = WP3 回归。
    // 注意: `Pkcs1v15Sign`/`sign_canonical` 由 Root EOS 持有,daemon 不该用。
    // `RsaPrivateKey::new`/`from_pkcs8_pem`/`from_pkcs1_pem` 都是私钥构造,daemon 禁。
    let forbidden = [
        "RsaPrivateKey::new",
        "RsaPrivateKey::from_pkcs8_pem",
        "RsaPrivateKey::from_pkcs1_pem",
        "generate_ephemeral", // Root signing.rs 才允许 (dev opt-in); daemon 永远禁
    ];

    for tok in forbidden {
        if let Some(line_no) = first_occurrence_line(production, tok) {
            panic!(
                "WP3 governance violation: daemon production code at line {line_no} \
                 contains `{tok}` which would mean self-signing AGIN. AGIN signing is \
                 collapsed to tree-root /api/v1/agent-identity/agent-id/issue; daemon \
                 MUST only申领 via `self_register`. If you need this symbol for a test, \
                 move it under `#[cfg(test)] mod tests`."
            );
        }
    }
}

/// daemon 必须保留 self_register 路径 (调 Root issue endpoint), 否则 WP3 收归形同虚设。
#[test]
fn daemon_retains_self_register_to_root_issue_endpoint() {
    let src = fs::read_to_string(DAEMON_AGENT_ID_RS).expect("read daemon agent_id.rs");
    assert!(
        src.contains("AGENT_ID_ISSUE_PATH"),
        "daemon agent_id.rs must reference AGENT_ID_ISSUE_PATH (Root issue endpoint)"
    );
    assert!(
        src.contains("/api/v1/agent-identity/agent-id/issue"),
        "AGENT_ID_ISSUE_PATH must match ROOT_ISSUE contract surface"
    );
    assert!(
        !src.contains("\"/authn/v1/agent-id/issue\""),
        "must not keep broken /authn/v1/agent-id/issue constant (live 404)"
    );
    assert!(
        src.contains("pub async fn self_register"),
        "self_register must remain as daemon's AGIN申领 path"
    );
}

fn production_code_cutoff(src: &str) -> usize {
    // 找第一个 `mod tests` (前缀 `#[cfg(test)]` 行紧接 `mod tests`); 之后视为测试代码。
    // 用最早一个 #[cfg(test)] 的位置作为 cutoff。
    src.find("#[cfg(test)]").unwrap_or(src.len())
}

fn first_occurrence_line(haystack: &str, needle: &str) -> Option<usize> {
    let pos = haystack.find(needle)?;
    Some(haystack[..pos].matches('\n').count() + 1)
}
