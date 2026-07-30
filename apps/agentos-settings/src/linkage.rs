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
                message: "已应用".into(),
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
        ApplyOutcome::Failed { message } => format!("失败：{message}"),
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
    }
}
