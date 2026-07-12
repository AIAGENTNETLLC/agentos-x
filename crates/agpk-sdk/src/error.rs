use thiserror::Error;

pub type Result<T> = std::result::Result<T, AgpkSdkError>;

#[derive(Debug, Error)]
pub enum AgpkSdkError {
    #[error("io: {0}")]
    Io(String),
    #[error("invalid package: {0}")]
    InvalidPackage(String),
    #[error("validate failed: {0}")]
    ValidateFailed(String),
}
