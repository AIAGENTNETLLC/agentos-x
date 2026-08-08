//! Apply → view state mapping (shipped, pure).
//! After a control, UI must re-read host or map typed result — never claim success on Err.

/// Outcome of a host control used by the UI layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// Host reported success; UI must re-probe.
    Success { message: String },
    /// Host reported failure; UI must NOT show success pill.
    Failed { message: String },
}

impl ApplyOutcome {
    pub fn from_result(r: Result<String, String>) -> Self {
        match r {
            Ok(message) => ApplyOutcome::Success { message },
            Err(message) => ApplyOutcome::Failed { message },
        }
    }

    pub fn from_unit(r: Result<(), String>) -> Self {
        match r {
            Ok(()) => ApplyOutcome::Success {
                message: crate::i18n::tr("已应用", "Applied"),
            },
            Err(message) => ApplyOutcome::Failed { message },
        }
    }

    pub fn is_success(&self) -> bool {
        matches!(self, ApplyOutcome::Success { .. })
    }

    pub fn message(&self) -> &str {
        match self {
            ApplyOutcome::Success { message } | ApplyOutcome::Failed { message } => message,
        }
    }

    /// Whether the UI should re-run the page probe (only on success).
    pub fn should_refresh(&self) -> bool {
        self.is_success()
    }
}

/// Merge probe summary into action feedback after refresh (pure).
pub fn linkage_status_line(outcome: &ApplyOutcome, post_summary: Option<&str>) -> String {
    match outcome {
        ApplyOutcome::Failed { message } => crate::i18n::tr(
            &format!("失败：{message}"),
            &format!("Failed: {message}"),
        ),
        ApplyOutcome::Success { message } => {
            if let Some(s) = post_summary {
                if !s.is_empty() {
                    return format!("{message} · {s}");
                }
            }
            message.clone()
        }
    }
}

/// Whether the bottom strip should paint a failure banner.
///
/// Product rule: sticky garbage is forbidden after successful nav/switch.
/// Show only honest failures with non-empty text while `action_ok` is false.
pub fn should_show_failure_banner(action_msg: &str, action_ok: bool) -> bool {
    if action_ok {
        return false;
    }
    let t = action_msg.trim();
    if t.is_empty() {
        return false;
    }
    // Soft / informational strings must not look like hard failures.
    let lower = t.to_ascii_lowercase();
    if lower.contains("reopen") || lower.contains("重新登录") || lower.contains("re-login") {
        return false;
    }
    true
}

/// Clear sticky failure state on successful page navigation / refresh.
pub fn clear_action_feedback() -> (String, bool) {
    (String::new(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_requires_refresh_failure_does_not() {
        let ok = ApplyOutcome::from_unit(Ok(()));
        assert!(ok.is_success());
        assert!(ok.should_refresh());
        let bad = ApplyOutcome::from_unit(Err("nmcli 不可用".into()));
        assert!(!bad.is_success());
        assert!(!bad.should_refresh());
        assert!(bad.message().contains("nmcli"));
    }

    #[test]
    fn from_result_maps_messages() {
        let o = ApplyOutcome::from_result(Ok("Wi‑Fi → true".into()));
        assert_eq!(o.message(), "Wi‑Fi → true");
        let e = ApplyOutcome::from_result(Err("权限不足".into()));
        assert!(!e.should_refresh());
    }

    #[test]
    fn linkage_status_includes_post_summary_on_success_only() {
        crate::i18n::set_ui_lang(crate::i18n::UiLang::Zh);
        let ok = ApplyOutcome::Success {
            message: "已切换".into(),
        };
        let line = linkage_status_line(&ok, Some("Wi‑Fi 开 · 已连接：Home"));
        assert!(line.contains("已切换"));
        assert!(line.contains("Wi‑Fi 开"));
        let bad = ApplyOutcome::Failed {
            message: "失败了".into(),
        };
        let line2 = linkage_status_line(&bad, Some("should-not-appear"));
        assert!(line2.starts_with("失败："));
        assert!(!line2.contains("should-not-appear"));
        crate::i18n::set_ui_lang(crate::i18n::UiLang::En);
        let line_en = linkage_status_line(
            &ApplyOutcome::Failed {
                message: "oops".into(),
            },
            None,
        );
        assert!(line_en.starts_with("Failed:"));
    }

    #[test]
    fn failure_banner_hidden_on_success_or_empty() {
        assert!(!should_show_failure_banner("失败：x", true));
        assert!(!should_show_failure_banner("", false));
        assert!(!should_show_failure_banner("   ", false));
        assert!(should_show_failure_banner("失败：nmcli 不可用", false));
        // re-login note is not a sticky failure strip
        assert!(!should_show_failure_banner("请重新登录以应用语言", false));
    }

    #[test]
    fn clear_action_feedback_resets_sticky_state() {
        let (msg, ok) = clear_action_feedback();
        assert!(msg.is_empty());
        assert!(!ok);
    }
}
