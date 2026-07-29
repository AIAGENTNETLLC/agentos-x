use thiserror::Error;

pub type Result<T> = std::result::Result<T, EdgeError>;

#[derive(Debug, Error)]
pub enum EdgeError {
    #[error("config: {0}")]
    Config(String),
    #[error("transport: {0}")]
    Transport(String),
    #[error("not_found: {0}")]
    NotFound(String),
    #[error("acl_denied: {0}")]
    AclDenied(String),
    #[error("invalid_args: {0}")]
    InvalidArgs(String),
    #[error("io: {0}")]
    Io(String),
    #[error("timeout: {0}")]
    Timeout(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("not_ready: {0}")]
    NotReady(String),
    #[error("quality: {0}")]
    Quality(String),
}

impl EdgeError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Config(_) => "config",
            Self::Transport(_) => "transport",
            Self::NotFound(_) => "not_found",
            Self::AclDenied(_) => "acl_denied",
            Self::InvalidArgs(_) => "invalid_args",
            Self::Io(_) => "io",
            Self::Timeout(_) => {
                // distinguish write ack in message
                "timeout"
            }
            Self::Unsupported(_) => "unsupported",
            Self::NotReady(_) => "not_ready",
            Self::Quality(_) => "quality",
        }
    }
}
