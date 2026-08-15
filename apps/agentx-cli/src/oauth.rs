/// OAuth 2.0 PKCE 授权码流（RFC 7636）——订阅式接入 #6
///
/// 铁律：
/// - JWT 只属于人，绝不入日志，绝不发给 agent
/// - agent 调 LLM 走 HMAC，两套完全独立
/// - 存盘 0600 原子写，父目录 0700
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// ──────────────────────────────────────────────────────────────────────────────
// 常量 & 类型
// ──────────────────────────────────────────────────────────────────────────────

const DEFAULT_OIDC_BASE_URL: &str = "https://api.agentnet.ink";
const CLIENT_ID: &str = "agentos-x-desktop";
const REDIRECT_PATH: &str = "/callback";
const CALLBACK_TIMEOUT_SECS: u64 = 120;

/// token 端点响应（只读我们需要的字段）。
#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    token_type: String,
    expires_in: u64,
}

/// 存盘结构（绝不含 expires_in，只存 expires_at unix 秒）。
#[derive(Debug, Serialize)]
struct OauthTokensFile {
    access_token: String,
    token_type: String,
    expires_at: u64,
}

// ──────────────────────────────────────────────────────────────────────────────
// PKCE 工具函数（pub(crate) 仅用于单测）
// ──────────────────────────────────────────────────────────────────────────────

/// 生成 code_verifier：base64url-no-pad(random 32 bytes)。
pub(crate) fn generate_code_verifier() -> String {
    let mut buf = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

/// S256: base64url-no-pad(sha256(verifier_bytes))。
pub(crate) fn code_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

/// 生成 state：base64url-no-pad(random 16 bytes)，防 CSRF。
pub(crate) fn generate_state() -> String {
    let mut buf = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

// ──────────────────────────────────────────────────────────────────────────────
// 回调请求解析（手写，不引 http server crate）
// ──────────────────────────────────────────────────────────────────────────────

/// 从首行 `GET /callback?key=val&... HTTP/1.1` 解析 query 参数。
pub(crate) fn parse_callback_query(request_line: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    // 找 ? 到首个空格之间的 query string
    let query = match request_line.find('?') {
        Some(q_start) => {
            let rest = &request_line[q_start + 1..];
            // 截到 HTTP/ 之前（或行尾）
            match rest.find(' ') {
                Some(end) => &rest[..end],
                None => rest,
            }
        }
        None => return map,
    };
    for pair in query.split('&') {
        let mut kv = pair.splitn(2, '=');
        let k = match kv.next() {
            Some(k) if !k.is_empty() => url_decode(k),
            _ => continue,
        };
        let v = kv.next().map(url_decode).unwrap_or_default();
        map.insert(k, v);
    }
    map
}

/// 最小 percent-decode（%XX → char）。
fn url_decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = hex_nibble(bytes[i + 1]);
            let lo = hex_nibble(bytes[i + 2]);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(char::from(h << 4 | l));
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(' ');
            i += 1;
            continue;
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// JWT 存盘（0600 原子写·父目录 0700）
// ──────────────────────────────────────────────────────────────────────────────

/// $AGENTX_HOME/credentials/oauth_tokens.json
pub(crate) fn oauth_tokens_path(home: &std::path::Path) -> PathBuf {
    home.join("credentials").join("oauth_tokens.json")
}

/// 原子写 oauth_tokens.json（0600）。铁律：access_token 绝不打印进日志。
fn persist_oauth_tokens(home: &std::path::Path, payload: &str) -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};

    let path = oauth_tokens_path(home);
    let parent = path.parent().ok_or("credentials dir has no parent")?;

    // 父目录 0700（仅 owner）。
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    // 兜底：已存在时 chmod 收紧。
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if parent.exists() {
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }

    // 原子写：先写 .tmp，再 rename 替换（消除 TOCTOU 与部分写风险）。
    let tmp_path = path.with_extension("json.tmp");
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp_path)?;
        f.write_all(payload.as_bytes())?;
        f.flush()?;
    }
    // 兜底：已存在文件 fchmod 收紧到 0600。
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp_path, &path)?;
    Ok(())
}

// ──────────────────────────────────────────────────────────────────────────────
// 主流程
// ──────────────────────────────────────────────────────────────────────────────

/// `agentx oauth-login [--port PORT]` 主入口。
pub async fn login(home: PathBuf, port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let base_url = std::env::var("ROOT_OIDC_BASE_URL")
        .unwrap_or_else(|_| DEFAULT_OIDC_BASE_URL.to_string());
    let base_url = base_url.trim_end_matches('/').to_string();

    let redirect_uri = format!("http://127.0.0.1:{}{}", port, REDIRECT_PATH);

    // 1. PKCE
    let verifier = generate_code_verifier();
    let challenge = code_challenge(&verifier);
    let state = generate_state();

    // 2. 构造 authorize URL
    let authorize_url = format!(
        "{}/oidc/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&state={}&code_challenge={}&code_challenge_method=S256&scope=openid",
        base_url,
        CLIENT_ID,
        percent_encode_redirect_uri(&redirect_uri),
        state,
        challenge,
    );

    // 3. 绑 127.0.0.1:port（提前绑端口，再开浏览器，避免竞态）。
    let listener = std::net::TcpListener::bind(format!("127.0.0.1:{}", port)).map_err(|e| {
        format!(
            "无法绑定 127.0.0.1:{}（端口可能已被占用）: {}",
            port, e
        )
    })?;
    listener.set_nonblocking(false)?;

    // 4. 拉起浏览器。
    eprintln!("正在打开浏览器进行 OAuth 登录…");
    eprintln!("如果浏览器未自动打开，请手动访问：\n{}", authorize_url);
    open_browser(&authorize_url);

    // 5. 等回调（超时 120s）。
    listener.set_nonblocking(true)?;
    let deadline = std::time::Instant::now() + Duration::from_secs(CALLBACK_TIMEOUT_SECS);

    let (code, returned_state) = loop {
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "登录超时（{}s 内未收到回调）。请重试。",
                CALLBACK_TIMEOUT_SECS
            )
            .into());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                // 读首行请求。
                let mut buf = [0u8; 4096];
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let n = match stream.read(&mut buf) {
                    Ok(n) => n,
                    Err(_) => continue,
                };
                let request = std::str::from_utf8(&buf[..n]).unwrap_or("");
                let first_line = request.lines().next().unwrap_or("");

                // 回浏览器响应（无论 state 是否一致都先响应·再报错）。
                let html = "<html><head><meta charset=\"utf-8\"></head><body>\
                    <h2>登录成功，可关闭此页</h2>\
                    <p>AgentOS X 已完成身份验证。</p>\
                    </body></html>";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    html.len(),
                    html
                );
                let _ = stream.write_all(response.as_bytes());
                drop(stream);

                let params = parse_callback_query(first_line);
                let code = params.get("code").cloned().unwrap_or_default();
                let ret_state = params.get("state").cloned().unwrap_or_default();

                if code.is_empty() {
                    return Err("回调未携带 code 参数".into());
                }
                break (code, ret_state);
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => return Err(format!("监听回调时出错: {}", e).into()),
        }
    };

    // 6. 校验 state（CSRF 防护）。
    if returned_state != state {
        return Err("OAuth state 校验失败（CSRF 检测）。请重新登录。".into());
    }

    // 7. 换取 token（POST application/x-www-form-urlencoded）。
    let token_url = format!("{}/oidc/oauth/token", base_url);
    let body = format!(
        "grant_type=authorization_code&code={}&redirect_uri={}&code_verifier={}&client_id={}",
        percent_encode_component(&code),
        percent_encode_redirect_uri(&redirect_uri),
        percent_encode_component(&verifier),
        CLIENT_ID,
    );

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;
    let resp = client
        .post(&token_url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await?;

    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("token 端点返回 {}: {}", status, text).into());
    }

    let token_resp: TokenResponse = resp.json().await.map_err(|e| {
        format!("token 响应 JSON 解析失败: {}", e)
    })?;

    // 8. 计算 expires_at·存盘。
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let expires_at = now_unix.saturating_add(token_resp.expires_in);

    let file_payload = serde_json::to_string(&OauthTokensFile {
        access_token: token_resp.access_token,
        token_type: token_resp.token_type,
        expires_at,
    })?;

    persist_oauth_tokens(&home, &file_payload)?;

    let token_path = oauth_tokens_path(&home);
    eprintln!("OAuth 登录成功。Token 已存入 {} (0600)", token_path.display());
    // 铁律：access_token 绝不进 stdout/stderr/日志。
    eprintln!("  token_type: bearer  expires_at(unix): {}", expires_at);

    Ok(())
}

// ──────────────────────────────────────────────────────────────────────────────
// 工具：URL 编码
// ──────────────────────────────────────────────────────────────────────────────

/// percent-encode redirect_uri（整体编码 `:` `/` `?` 等保留字符）。
fn percent_encode_redirect_uri(uri: &str) -> String {
    percent_encode_component(uri)
}

/// percent-encode 单个 query 参数值（保守：只留 unreserved chars 不编码）。
fn percent_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        // unreserved: A-Z a-z 0-9 - _ . ~
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(hex_upper(b >> 4));
            out.push(hex_upper(b & 0xf));
        }
    }
    out
}

fn hex_upper(n: u8) -> char {
    if n < 10 { (b'0' + n) as char } else { (b'A' + n - 10) as char }
}

/// 尝试拉起浏览器（Linux: xdg-open；失败只打印 URL 让用户手动开，不 panic）。
fn open_browser(url: &str) {
    // 非 Linux 也尝试 open（macOS）/ start（Windows），失败降级。
    let cmds: &[(&str, &[&str])] = &[
        ("xdg-open", &[]),
        ("open", &[]),        // macOS
        ("cmd", &["/C", "start"]), // Windows
    ];
    for (prog, prefix_args) in cmds {
        let mut args: Vec<&str> = prefix_args.to_vec();
        args.push(url);
        match std::process::Command::new(prog).args(&args).spawn() {
            Ok(_) => return,
            Err(_) => continue,
        }
    }
    eprintln!("[oauth] 无法自动打开浏览器，请手动访问上方 URL。");
}

// ──────────────────────────────────────────────────────────────────────────────
// 单测
// ──────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7636 附录 B 测试向量：
    /// verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
    /// challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    #[test]
    fn pkce_s256_rfc7636_test_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert_eq!(code_challenge(verifier), expected, "S256 challenge 与 RFC 7636 附录 B 向量不符");
    }

    /// callback 首行解析：code 与 state 正确提取。
    #[test]
    fn callback_parse_code_and_state() {
        let line = "GET /callback?code=ABC&state=XYZ HTTP/1.1";
        let params = parse_callback_query(line);
        assert_eq!(params.get("code").map(String::as_str), Some("ABC"));
        assert_eq!(params.get("state").map(String::as_str), Some("XYZ"));
    }

    /// callback 解析：空 query（无 ? 号）不崩溃，返空 map。
    #[test]
    fn callback_parse_no_query() {
        let line = "GET /callback HTTP/1.1";
        let params = parse_callback_query(line);
        assert!(params.is_empty());
    }

    /// token 响应 JSON 解析 + expires_at 计算（固定 now 注入）。
    #[test]
    fn token_response_json_and_expires_at() {
        let json = r#"{"access_token":"jwt.token.here","token_type":"bearer","expires_in":3600}"#;
        let resp: TokenResponse = serde_json::from_str(json).expect("应能解析 token 响应");
        assert_eq!(resp.token_type, "bearer");
        assert_eq!(resp.expires_in, 3600);
        // access_token 值正确（仅测存在·铁律：不应打印）
        assert!(!resp.access_token.is_empty());

        // 固定 now = 1_000_000 验证 expires_at 计算
        let fixed_now: u64 = 1_000_000;
        let expires_at = fixed_now.saturating_add(resp.expires_in);
        assert_eq!(expires_at, 1_003_600);
    }

    /// percent_encode_component 对 redirect_uri 的编码正确性。
    #[test]
    fn redirect_uri_percent_encoded() {
        let uri = "http://127.0.0.1:8765/callback";
        let encoded = percent_encode_component(uri);
        assert_eq!(encoded, "http%3A%2F%2F127.0.0.1%3A8765%2Fcallback");
    }

    /// url_decode 基础功能：%XX 与 + 号解码。
    #[test]
    fn url_decode_basic() {
        assert_eq!(url_decode("hello%20world"), "hello world");
        assert_eq!(url_decode("foo+bar"), "foo bar");
        assert_eq!(url_decode("abc"), "abc");
    }
}
