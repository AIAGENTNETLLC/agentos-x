//! Human approval: session-first, local TTY/desktop fallback (Spec D6/D7).
//! No sensitivity tiers — only human choice + unsigned ack.

use super::types::{AgpkError, AgpkErrorCode, ApprovalInput, ApprovalRecord};
use std::io::{self, BufRead, Write};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalChannel {
    Session,
    Local,
}

impl ApprovalChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Local => "local",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    pub op: String,
    pub package_id: String,
    pub package_name: String,
    pub version: String,
    pub ahcp_signed: bool,
    pub options_summary: String,
}

#[derive(Debug, Clone)]
pub struct ApprovalResult {
    pub channel: ApprovalChannel,
    pub confirmed: bool,
    pub ack_unsigned: bool,
    pub actor: Option<String>,
    pub note: Option<String>,
}

impl ApprovalResult {
    pub fn to_record(&self) -> ApprovalRecord {
        ApprovalRecord {
            channel: self.channel.as_str().to_string(),
            confirmed: self.confirmed,
            ack_unsigned: self.ack_unsigned,
            actor: self.actor.clone(),
            note: self.note.clone(),
            gate_id: None,
            options_fingerprint: None,
        }
    }
}

/// Approver policy: session preferred, then local interactive.
#[derive(Debug, Clone, Default)]
pub struct Approver {
    /// When true, `stdin` prompt is allowed for local channel.
    pub allow_interactive_local: bool,
}

impl Approver {
    pub fn resolve(
        &self,
        req: &ApprovalRequest,
        input: &ApprovalInput,
    ) -> Result<ApprovalResult, AgpkError> {
        // Session-first: caller already obtained human choice via IM/session.
        if input.session_approved || (input.channel.as_deref() == Some("session") && input.confirmed)
        {
            return self.finalize(ApprovalChannel::Session, input, req);
        }

        // Explicit non-interactive confirmation via args (agent tool with human UI payload).
        if input.confirmed {
            let channel = match input.channel.as_deref() {
                Some("local") => ApprovalChannel::Local,
                _ => ApprovalChannel::Session,
            };
            return self.finalize(channel, input, req);
        }

        // Local interactive fallback (TTY).
        if self.allow_interactive_local || input.allow_local_prompt {
            return self.prompt_local(req, input);
        }

        Err(AgpkError::new(
            AgpkErrorCode::ApprovalUnavailable,
            "human approval unavailable: no session confirmation and local prompt disabled",
        ))
    }

    fn finalize(
        &self,
        channel: ApprovalChannel,
        input: &ApprovalInput,
        req: &ApprovalRequest,
    ) -> Result<ApprovalResult, AgpkError> {
        if !input.confirmed && !input.session_approved {
            return Err(AgpkError::new(
                AgpkErrorCode::ApprovalRequired,
                format!(
                    "human must approve {op} of {id}",
                    op = req.op,
                    id = req.package_id
                ),
            ));
        }
        if !req.ahcp_signed && !input.ack_unsigned {
            return Err(AgpkError::new(
                AgpkErrorCode::UnsignedAckRequired,
                format!(
                    "package {} has no AHCP signature; require explicit checkbox or 'y' ack_unsigned",
                    req.package_id
                ),
            ));
        }
        Ok(ApprovalResult {
            channel,
            confirmed: true,
            ack_unsigned: input.ack_unsigned || req.ahcp_signed,
            actor: input.actor.clone(),
            note: if req.ahcp_signed {
                None
            } else {
                Some("unsigned_ahcp_ack".into())
            },
        })
    }

    fn prompt_local(
        &self,
        req: &ApprovalRequest,
        input: &ApprovalInput,
    ) -> Result<ApprovalResult, AgpkError> {
        // Desktop first (zenity/kdialog), then TTY — Spec D6 local fallback / P3.2.
        if desktop_session_present() {
            if let Some(ok) = try_desktop_confirm(req) {
                if !ok {
                    return Err(AgpkError::new(
                        AgpkErrorCode::ApprovalRequired,
                        "human declined desktop approval dialog",
                    ));
                }
                let mut merged = input.clone();
                merged.confirmed = true;
                if !req.ahcp_signed {
                    merged.ack_unsigned = true;
                }
                return self.finalize(ApprovalChannel::Local, &merged, req);
            }
            // fall through to TTY if no dialog tool
        }
        self.prompt_tty(req, input)
    }

    fn prompt_tty(
        &self,
        req: &ApprovalRequest,
        input: &ApprovalInput,
    ) -> Result<ApprovalResult, AgpkError> {
        let mut stdout = io::stdout();
        let _ = writeln!(
            stdout,
            "\n=== AGPK human approval (local TTY) ===\n\
             op: {}\n\
             package: {} ({})\n\
             version: {}\n\
             ahcp_signed: {}\n\
             options: {}\n",
            req.op, req.package_name, req.package_id, req.version, req.ahcp_signed, req.options_summary
        );
        if !req.ahcp_signed {
            let _ = writeln!(
                stdout,
                "⚠ SECURITY: this package has NO AHCP signature from AgentNet.\n\
                 Install only if you trust the vendor and the artifact.\n\
                 Type y to acknowledge and continue, or anything else to cancel."
            );
        } else {
            let _ = writeln!(
                stdout,
                "Type y to approve {}, or anything else to cancel.",
                req.op
            );
        }
        let _ = write!(stdout, "> ");
        let _ = stdout.flush();

        let mut line = String::new();
        io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, format!("read local approval: {e}")))?;
        let answer = line.trim().to_ascii_lowercase();
        let yes = answer == "y" || answer == "yes";
        if !yes {
            return Err(AgpkError::new(
                AgpkErrorCode::ApprovalRequired,
                "human declined local approval",
            ));
        }
        let mut merged = input.clone();
        merged.confirmed = true;
        if !req.ahcp_signed {
            merged.ack_unsigned = true;
        }
        self.finalize(ApprovalChannel::Local, &merged, req)
    }
}

fn desktop_session_present() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some()
}

/// Returns Some(true/false) if a desktop dialog was shown; None if no dialog tool available.
fn try_desktop_confirm(req: &ApprovalRequest) -> Option<bool> {
    let title = format!("AGPK · {}", req.op);
    let mut text = format!(
        "操作: {}\n软件: {} ({})\n版本: {}\nAHCP 签名: {}\n\n{}",
        req.op,
        req.package_name,
        req.package_id,
        req.version,
        if req.ahcp_signed { "是" } else { "否 ⚠" },
        req.options_summary
    );
    if !req.ahcp_signed {
        text.push_str(
            "\n\n⚠ 安全提示：该包未带 AgentNet AHCP 签名。\n\
             仅在你信任厂商与制品时继续。\n\
             点击「确定」视为已勾选「我已知晓」。",
        );
    } else {
        text.push_str("\n\n点击「确定」批准此操作。");
    }

    // Prefer zenity (common on Linux desktops), then kdialog, then yad.
    if which("zenity") {
        let mut cmd = std::process::Command::new("zenity");
        cmd.args(["--question", "--title", &title, "--width=420", "--text", &text]);
        if !req.ahcp_signed {
            cmd.args(["--ok-label", "我已知晓并继续", "--cancel-label", "取消"]);
        } else {
            cmd.args(["--ok-label", "确认", "--cancel-label", "取消"]);
        }
        return Some(cmd.status().map(|s| s.success()).unwrap_or(false));
    }
    if which("kdialog") {
        let mut cmd = std::process::Command::new("kdialog");
        cmd.args(["--yesno", &text, "--title", &title]);
        return Some(cmd.status().map(|s| s.success()).unwrap_or(false));
    }
    if which("yad") {
        let mut cmd = std::process::Command::new("yad");
        cmd.args([
            "--question",
            "--title",
            &title,
            "--text",
            &text,
            "--button=确认:0",
            "--button=取消:1",
        ]);
        return Some(cmd.status().map(|s| s.success()).unwrap_or(false));
    }
    None
}

fn which(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let p = dir.join(name);
                p.is_file()
            })
        })
        .unwrap_or(false)
}

/// Security prompt text for unsigned packages (for session/UI display).
pub fn unsigned_security_prompt(package_id: &str, name: &str) -> String {
    format!(
        "安全提示：软件包「{name}」({package_id}) 未带 AgentNet AHCP 签名。\
         安装前请确认你信任该厂商与制品。继续须显式勾选或输入 y。"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(signed: bool) -> ApprovalRequest {
        ApprovalRequest {
            op: "install".into(),
            package_id: "demo.hello".into(),
            package_name: "Hello".into(),
            version: "1.0.0".into(),
            ahcp_signed: signed,
            options_summary: "install Hello 1.0.0".into(),
        }
    }

    #[test]
    fn session_approved_signed_ok() {
        let a = Approver::default();
        let r = a
            .resolve(
                &req(true),
                &ApprovalInput {
                    session_approved: true,
                    confirmed: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(r.confirmed);
        assert_eq!(r.channel, ApprovalChannel::Session);
    }

    #[test]
    fn unsigned_requires_ack() {
        let a = Approver::default();
        let err = a
            .resolve(
                &req(false),
                &ApprovalInput {
                    confirmed: true,
                    session_approved: true,
                    ack_unsigned: false,
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(err.code(), &AgpkErrorCode::UnsignedAckRequired);
    }

    #[test]
    fn unsigned_with_ack_ok() {
        let a = Approver::default();
        let r = a
            .resolve(
                &req(false),
                &ApprovalInput {
                    confirmed: true,
                    session_approved: true,
                    ack_unsigned: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(r.ack_unsigned);
    }

    #[test]
    fn unavailable_without_session_or_local() {
        let a = Approver {
            allow_interactive_local: false,
        };
        let err = a
            .resolve(&req(true), &ApprovalInput::default())
            .unwrap_err();
        assert_eq!(err.code(), &AgpkErrorCode::ApprovalUnavailable);
    }
}
