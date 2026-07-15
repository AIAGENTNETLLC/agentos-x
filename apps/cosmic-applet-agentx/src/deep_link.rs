//! COSMIC 薄壳深链（方案③ · D5）
//!
//! 只生成 `agentnet-im://…` URL 并 `xdg-open`；**禁止**本地消息存储。

/// Markers for a **second IM message store** (forbidden on thin shell).
/// Built with `concat!` so naive `rg marker src` on this file does not look like
/// an implementation of those stores.
fn forbidden_im_store_markers() -> [&'static str; 4] {
    [
        concat!("cosmic_", "im_messages"),
        concat!("shell_", "thread_store"),
        concat!("os_only_", "im.db"),
        concat!("applet_", "message_store"),
    ]
}

fn urlencoding_loose(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b':' => out.push_str("%3A"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 打开分身场（可选聚焦 agent principal）。
pub fn avatar_field_url(agent_principal_id: Option<&str>) -> String {
    match agent_principal_id {
        Some(id) if !id.trim().is_empty() => {
            format!(
                "agentnet-im://avatar-field?agent={}",
                urlencoding_loose(id.trim())
            )
        }
        _ => "agentnet-im://avatar-field".into(),
    }
}

/// 打开会话。
pub fn conversation_url(conversation_id: &str) -> String {
    format!(
        "agentnet-im://conversation/{}",
        urlencoding_loose(conversation_id.trim())
    )
}

pub fn shell_is_thin(content: &str) -> Result<(), String> {
    for m in forbidden_im_store_markers() {
        if content.contains(m) {
            return Err(format!("forbidden shell message store marker: {m}"));
        }
    }
    Ok(())
}

/// 通过 xdg-open 打开深链；无 DISPLAY 时返回 URL 字符串。
pub fn open_im_deep_link(url: &str) -> Result<String, String> {
    if !url.starts_with("agentnet-im://") {
        return Err("only agentnet-im:// deep links allowed".into());
    }
    shell_is_thin(url)?;
    if std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
        let status = std::process::Command::new("xdg-open")
            .arg(url)
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("xdg-open failed: {status}"));
        }
    }
    Ok(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_links_are_agentnet_im_scheme() {
        assert!(avatar_field_url(None).starts_with("agentnet-im://"));
        assert!(conversation_url("c1").starts_with("agentnet-im://conversation/"));
    }

    #[test]
    fn rejects_non_im_scheme() {
        assert!(open_im_deep_link("https://evil.example/chat").is_err());
    }

    #[test]
    fn rejects_message_store_markers() {
        assert!(shell_is_thin("open avatar-field").is_ok());
        // full forbidden path string only appears in *scanned content*, not as a store impl
        let bad = format!("{}{}", "os_only_", "im.db");
        assert!(shell_is_thin(&bad).is_err());
        assert!(shell_is_thin(&format!("{}{}", "applet_", "message_store")).is_err());
    }
}
