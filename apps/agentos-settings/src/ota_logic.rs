//! Pure OTA UI interpretation — tested without D-Bus.
//! Used by the shipped agentos-settings binary for Check/GetStatus results.

use serde_json::Value;

/// Result of interpreting UpdateManager Check JSON for the 系统更新 page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckView {
    pub update_available: bool,
    pub target_version: String,
    pub size_label: String,
    pub notes: String,
    pub status_line: String,
}

/// Result of interpreting UpdateStatus JSON for progress / human status.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusView {
    pub current_version: Option<String>,
    pub target_version: Option<String>,
    pub progress: f32,
    pub status_line: String,
    pub update_available: bool,
}

/// Format byte size for humans (shipped UI helper).
pub fn format_size(n: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let x = n as f64;
    if x >= GB {
        format!("{:.1} GB", x / GB)
    } else if x >= MB {
        format!("{:.1} MB", x / MB)
    } else if x >= KB {
        format!("{:.0} KB", x / KB)
    } else {
        format!("{n} B")
    }
}

/// True when Check JSON represents a usable target (not empty / not placeholder).
pub fn is_usable_target(version: &str, size_bytes: u64) -> bool {
    let v = version.trim();
    !v.is_empty() && v != "1.0.0-placeholder" && size_bytes > 0
}

/// Interpret UpdateInfo JSON from UpdateManager.Check (shipped path).
/// `english`: product UI language (true = en_US, false = zh_CN).
pub fn interpret_check_json(info: &Value) -> CheckView {
    interpret_check_json_lang(info, false)
}

pub fn interpret_check_json_lang(info: &Value, english: bool) -> CheckView {
    let ver = info
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let size = info.get("size_bytes").and_then(|v| v.as_u64()).unwrap_or(0);
    let notes = info
        .get("release_notes")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    if is_usable_target(&ver, size) {
        CheckView {
            update_available: true,
            target_version: ver.clone(),
            size_label: format_size(size),
            notes,
            status_line: if english {
                format!("Update available {ver}")
            } else {
                format!("发现可用更新 {ver}")
            },
        }
    } else {
        CheckView {
            update_available: false,
            target_version: String::new(),
            size_label: String::new(),
            notes: notes.clone(),
            status_line: if notes.is_empty() {
                if english {
                    "No updates available".into()
                } else {
                    "当前无可用更新".into()
                }
            } else {
                notes
            },
        }
    }
}

/// Map GetStatus phase to human status line + progress.
/// OTA daemon 自由文本消息本地化（已知模板提参翻译，未知原文回落——诚实不冒充）。
/// daemon（agentos-update-core/orchestrator、product-agentx/ota_product）只发中文模板，
/// Settings chrome 必须随会话语言（G2 漏翻实证：EN 会话下「已是最新」中文上桌）。
pub fn localize_ota_message(english: bool, msg: &str) -> String {
    if !english || msg.is_empty() {
        return msg.to_string();
    }
    // 模板：已是最新或更高版本（当前 {cur}，远端 {rem}）
    if let Some(rest) = msg.strip_prefix("已是最新或更高版本（当前 ") {
        if let Some(inner) = rest.strip_suffix('）') {
            if let Some((cur, rem)) = inner.split_once("，远端 ") {
                return format!("Already up to date (current {cur}, remote {rem})");
            }
        }
    }
    match msg {
        "网络不可达" => "Network unreachable".into(),
        _ => msg.to_string(),
    }
}

pub fn interpret_status_json(st: &Value) -> StatusView {
    interpret_status_json_lang(st, false)
}

pub fn interpret_status_json_lang(st: &Value, english: bool) -> StatusView {
    let current = st
        .get("current_version")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    let target = st
        .get("target_version")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    let mut progress = st
        .get("progress")
        .and_then(|v| v.as_f64())
        .map(|p| p.clamp(0.0, 1.0) as f32)
        .unwrap_or(0.0);
    if let (Some(done), Some(total)) = (
        st.get("bytes_done").and_then(|v| v.as_u64()),
        st.get("bytes_total").and_then(|v| v.as_u64()),
    ) {
        if total > 0 {
            progress = progress.max((done as f32) / (total as f32));
        }
    }
    let phase = st.get("phase").and_then(|v| v.as_str()).unwrap_or("idle");
    let err = st
        .get("last_error_message")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let (status_line, update_available) = match phase {
        "downloading" => (
            if english {
                "Downloading…".into()
            } else {
                "正在下载…".into()
            },
            target.is_some(),
        ),
        "verifying" => (
            if english {
                "Verifying…".into()
            } else {
                "正在校验…".into()
            },
            target.is_some(),
        ),
        "writing_inactive_slot" | "preflight" => (
            if english {
                "Installing…".into()
            } else {
                "正在安装…".into()
            },
            target.is_some(),
        ),
        "ready_to_reboot" | "committed" => (
            if english {
                "Update complete".into()
            } else {
                "更新完成".into()
            },
            false,
        ),
        "failed" => (
            if err.is_empty() {
                if english {
                    "Update failed".into()
                } else {
                    "更新未完成".into()
                }
            } else {
                localize_ota_message(english, err)
            },
            true,
        ),
        "update_available" => (
            if english {
                format!("Update available {}", target.as_deref().unwrap_or(""))
            } else {
                format!("发现可用更新 {}", target.as_deref().unwrap_or(""))
            }
            .trim()
            .to_string(),
            true,
        ),
        "checking" => (
            if english {
                "Checking for updates…".into()
            } else {
                "正在检查更新…".into()
            },
            false,
        ),
        "idle" => {
            if !err.is_empty() && target.is_none() {
                (localize_ota_message(english, err), false)
            } else if let Some(ref t) = target {
                (
                    if english {
                        format!("Update available {t}")
                    } else {
                        format!("发现可用更新 {t}")
                    },
                    true,
                )
            } else {
                (
                    if english {
                        "Ready".into()
                    } else {
                        "就绪".into()
                    },
                    false,
                )
            }
        }
        other => (
            if english {
                format!("Status: {other}")
            } else {
                format!("状态：{other}")
            },
            target.is_some(),
        ),
    };

    StatusView {
        current_version: current,
        target_version: target,
        progress,
        status_line,
        update_available,
    }
}

/// Parse gdbus `call` stdout for a returned string JSON payload.
/// Formats: `('{...}',)` or `("{...}",)`.
pub fn extract_gdbus_string(s: &str) -> Option<String> {
    let s = s.trim();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i] != b'\'' && bytes[i] != b'"' {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let q = bytes[i];
    i += 1;
    // F-乱码：按字节收集后整体 UTF-8 解码。旧实现逐字节 `c as char` 推入，
    // 多字节字符（发行说明/错误文案里的中文）会被炸成 U+00xx 双编码乱码。
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len().saturating_sub(i));
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'\\' && i + 1 < bytes.len() {
            out.push(bytes[i + 1]);
            i += 2;
            continue;
        }
        if c == q {
            break;
        }
        out.push(c);
        i += 1;
    }
    if !out.starts_with(b"{") {
        return None;
    }
    String::from_utf8(out).ok()
}

/// Pick first non-empty trimmed line from version stamp files content (pure).
pub fn pick_version_from_stamps(contents: &[(&str, &str)]) -> String {
    for (_path, body) in contents {
        let t = body.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    "unknown".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn usable_target_requires_version_and_size() {
        assert!(!is_usable_target("", 100));
        assert!(!is_usable_target("1.0.0-placeholder", 100));
        assert!(!is_usable_target("1.3.23", 0));
        assert!(is_usable_target("1.3.23", 52_000_000));
    }

    #[test]
    fn interpret_check_available() {
        let info = json!({
            "version": "1.3.23",
            "size_bytes": 52322767,
            "release_notes": "IM + settings bridge"
        });
        let v = interpret_check_json(&info);
        assert!(v.update_available);
        assert_eq!(v.target_version, "1.3.23");
        assert!(v.size_label.contains("MB") || v.size_label.contains("GB"));
        assert!(v.status_line.contains("1.3.23"));
        assert!(v.status_line.contains("发现可用更新"));
        let en = interpret_check_json_lang(&info, true);
        assert!(en.status_line.contains("Update available"));
        assert!(en.status_line.contains("1.3.23"));
    }

    #[test]
    fn interpret_check_no_update_with_reason() {
        let info = json!({
            "version": "",
            "size_bytes": 0,
            "release_notes": "已是最新或更高版本（当前 1.3.23，远端 1.3.22）"
        });
        let v = interpret_check_json(&info);
        assert!(!v.update_available);
        assert!(v.target_version.is_empty());
        assert!(v.status_line.contains("已是最新"));
    }

    #[test]
    fn interpret_check_placeholder_rejected() {
        let info = json!({
            "version": "1.0.0-placeholder",
            "size_bytes": 1,
            "release_notes": ""
        });
        let v = interpret_check_json(&info);
        assert!(!v.update_available);
        assert_eq!(v.status_line, "当前无可用更新");
    }

    #[test]
    fn interpret_status_downloading_progress() {
        let st = json!({
            "current_version": "1.3.21",
            "target_version": "1.3.23",
            "phase": "downloading",
            "progress": 0.4,
            "bytes_done": 20_000_000,
            "bytes_total": 50_000_000
        });
        let v = interpret_status_json(&st);
        assert_eq!(v.current_version.as_deref(), Some("1.3.21"));
        assert_eq!(v.target_version.as_deref(), Some("1.3.23"));
        assert!(v.progress >= 0.4);
        assert_eq!(v.status_line, "正在下载…");
        assert!(v.update_available);
    }

    #[test]
    fn interpret_status_failed_uses_error() {
        let st = json!({
            "current_version": "1.3.21",
            "phase": "failed",
            "last_error_message": "网络不可达"
        });
        let v = interpret_status_json(&st);
        assert_eq!(v.status_line, "网络不可达");
        assert!(v.update_available);
    }

    #[test]
    fn extract_gdbus_json_payload() {
        let raw = r#"('{ "version": "1.3.23", "size_bytes": 10 }',)"#;
        let s = extract_gdbus_string(raw).expect("parse");
        assert!(s.contains("1.3.23"));
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["version"], "1.3.23");
    }

    #[test]
    fn extract_gdbus_preserves_utf8_chinese() {
        // F-乱码回归：中文消息不得炸成双编码（旧实现逐字节 as char 的 bug）。
        let raw = "('{\"phase\":\"idle\",\"last_error_message\":\"已是最新或更高版本（当前 1.3.31，远端 1.3.31）\"}',)";
        let s = extract_gdbus_string(raw).expect("parse");
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(
            v["last_error_message"].as_str().unwrap(),
            "已是最新或更高版本（当前 1.3.31，远端 1.3.31）"
        );
    }

    #[test]
    fn extract_gdbus_rejects_non_json() {
        assert!(extract_gdbus_string("(true,)").is_none());
        assert!(extract_gdbus_string("").is_none());
    }

    #[test]
    fn localize_ota_message_en_templates() {
        // G2 漏翻回归：EN 会话下 daemon 中文模板必须翻译上桌
        assert_eq!(
            localize_ota_message(true, "已是最新或更高版本（当前 1.3.31，远端 1.3.31）"),
            "Already up to date (current 1.3.31, remote 1.3.31)"
        );
        assert_eq!(localize_ota_message(true, "网络不可达"), "Network unreachable");
        // 未知消息原文回落（诚实不冒充）；中文模式不翻
        assert_eq!(localize_ota_message(true, "奇怪的新错误"), "奇怪的新错误");
        assert_eq!(
            localize_ota_message(false, "已是最新或更高版本（当前 1，远端 2）"),
            "已是最新或更高版本（当前 1，远端 2）"
        );
        // EN 模式下 idle+err 的 status_line 走翻译
        let st: Value = serde_json::json!({
            "phase": "idle",
            "last_error_message": "已是最新或更高版本（当前 1.3.31，远端 1.3.31）"
        });
        assert_eq!(
            interpret_status_json_lang(&st, true).status_line,
            "Already up to date (current 1.3.31, remote 1.3.31)"
        );
    }

    #[test]
    fn pick_version_prefers_first_nonempty() {
        let stamps = [
            ("/etc/agentos-version", "  1.3.21\n"),
            ("/opt/agentx/runtime.version", "9.9.9"),
        ];
        assert_eq!(pick_version_from_stamps(&stamps), "1.3.21");
        let empty = [("/etc/agentos-version", "  \n"), ("/opt/agentx/version", "")];
        assert_eq!(pick_version_from_stamps(&empty), "unknown");
    }

    #[test]
    fn format_size_boundaries() {
        assert_eq!(format_size(500), "500 B");
        assert!(format_size(2048).contains("KB"));
        assert!(format_size(5_000_000).contains("MB"));
    }
}
