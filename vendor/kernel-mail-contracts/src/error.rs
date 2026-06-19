use thiserror::Error;

#[derive(Debug, Error)]
pub enum MailError {
    #[error("mailbox not found: {address}")]
    MailboxNotFound { address: String },

    #[error("message not found in folder '{folder}', uid={uid}")]
    MailMessageNotFound { folder: String, uid: u32 },

    #[error("send denied: {reason}")]
    SendDenied { reason: String },

    #[error("relay failed: {detail}")]
    RelayFailed { detail: String },

    #[error("IMAP error: {detail}")]
    ImapError { detail: String },

    #[error("SMTP error: {detail}")]
    SmtpError { detail: String },

    #[error("account request not found: {id}")]
    AccountRequestNotFound { id: String },

    #[error("account request state invalid: current={current}, attempted={attempted}")]
    AccountRequestStateInvalid { current: String, attempted: String },

    #[error("provisioning failed: {detail}")]
    ProvisioningFailed { detail: String },

    #[error("unauthorized: actor={actor}, capability={capability}")]
    Unauthorized { actor: String, capability: String },

    #[error("validation error: field={field}, {message}")]
    ValidationError { field: String, message: String },
}

impl MailError {
    pub fn http_status(&self) -> u16 {
        match self {
            MailError::MailboxNotFound { .. } => 404,
            MailError::MailMessageNotFound { .. } => 404,
            MailError::SendDenied { .. } => 403,
            MailError::RelayFailed { .. } => 502,
            MailError::ImapError { .. } => 502,
            MailError::SmtpError { .. } => 502,
            MailError::AccountRequestNotFound { .. } => 404,
            MailError::AccountRequestStateInvalid { .. } => 409,
            MailError::ProvisioningFailed { .. } => 500,
            MailError::Unauthorized { .. } => 403,
            MailError::ValidationError { .. } => 422,
        }
    }
}
