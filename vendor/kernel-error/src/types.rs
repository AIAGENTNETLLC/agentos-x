use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Unified error code enum for all kernel errors
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    // Authentication errors (1xxx)
    AuthMissingCredentials,
    AuthInvalidCredentials,
    AuthTokenExpired,
    AuthTokenInvalid,
    AuthInsufficientPermissions,

    // Resource errors (2xxx)
    ResourceNotFound,
    ResourceAlreadyExists,
    ResourceConflict,
    ResourceDeleted,

    // Validation errors (3xxx)
    ValidationInvalidInput,
    ValidationMissingField,
    ValidationConstraintViolation,

    // Network errors (4xxx)
    NetworkConnectionFailed,
    NetworkTimeout,
    NetworkUnreachable,

    // Storage errors (5xxx)
    StorageReadFailed,
    StorageWriteFailed,
    StorageNotAvailable,

    // Internal errors (9xxx)
    InternalUnexpected,
    InternalConfiguration,
    InternalAssertionFailed,
}

impl ErrorCode {
    pub fn code_str(&self) -> &'static str {
        match self {
            ErrorCode::AuthMissingCredentials => "auth_missing_credentials",
            ErrorCode::AuthInvalidCredentials => "auth_invalid_credentials",
            ErrorCode::AuthTokenExpired => "auth_token_expired",
            ErrorCode::AuthTokenInvalid => "auth_token_invalid",
            ErrorCode::AuthInsufficientPermissions => "auth_insufficient_permissions",
            ErrorCode::ResourceNotFound => "resource_not_found",
            ErrorCode::ResourceAlreadyExists => "resource_already_exists",
            ErrorCode::ResourceConflict => "resource_conflict",
            ErrorCode::ResourceDeleted => "resource_deleted",
            ErrorCode::ValidationInvalidInput => "validation_invalid_input",
            ErrorCode::ValidationMissingField => "validation_missing_field",
            ErrorCode::ValidationConstraintViolation => "validation_constraint_violation",
            ErrorCode::NetworkConnectionFailed => "network_connection_failed",
            ErrorCode::NetworkTimeout => "network_timeout",
            ErrorCode::NetworkUnreachable => "network_unreachable",
            ErrorCode::StorageReadFailed => "storage_read_failed",
            ErrorCode::StorageWriteFailed => "storage_write_failed",
            ErrorCode::StorageNotAvailable => "storage_not_available",
            ErrorCode::InternalUnexpected => "internal_unexpected",
            ErrorCode::InternalConfiguration => "internal_configuration",
            ErrorCode::InternalAssertionFailed => "internal_assertion_failed",
        }
    }

    pub fn http_status(&self) -> u16 {
        match self {
            ErrorCode::AuthMissingCredentials
            | ErrorCode::AuthInvalidCredentials
            | ErrorCode::AuthTokenExpired
            | ErrorCode::AuthTokenInvalid
            | ErrorCode::AuthInsufficientPermissions => 401,

            ErrorCode::ResourceNotFound => 404,
            ErrorCode::ResourceAlreadyExists
            | ErrorCode::ResourceConflict
            | ErrorCode::ResourceDeleted => 409,

            ErrorCode::ValidationInvalidInput
            | ErrorCode::ValidationMissingField
            | ErrorCode::ValidationConstraintViolation => 400,

            ErrorCode::NetworkConnectionFailed
            | ErrorCode::NetworkTimeout
            | ErrorCode::NetworkUnreachable => 503,

            ErrorCode::StorageReadFailed
            | ErrorCode::StorageWriteFailed
            | ErrorCode::StorageNotAvailable => 500,

            ErrorCode::InternalUnexpected
            | ErrorCode::InternalConfiguration
            | ErrorCode::InternalAssertionFailed => 500,
        }
    }
}

/// Unified kernel error structure
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KernelError {
    pub code: ErrorCode,
    pub message: String,
    pub details: Option<serde_json::Value>,
    pub request_id: Option<String>,
    pub source: Option<String>,
}

impl KernelError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
            request_id: None,
            source: None,
        }
    }

    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }

    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    pub fn not_found(resource: &str, id: &str) -> Self {
        Self::new(
            ErrorCode::ResourceNotFound,
            format!("{} '{}' not found", resource, id),
        )
    }

    pub fn already_exists(resource: &str, id: &str) -> Self {
        Self::new(
            ErrorCode::ResourceAlreadyExists,
            format!("{} '{}' already exists", resource, id),
        )
    }

    pub fn invalid_input(field: &str, reason: &str) -> Self {
        Self::new(
            ErrorCode::ValidationInvalidInput,
            format!("invalid {}: {}", field, reason),
        )
    }
}

impl std::fmt::Display for KernelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code.code_str(), self.message)
    }
}

impl std::error::Error for KernelError {}

/// Result type alias for kernel operations
pub type KernelResult<T> = Result<T, KernelError>;

/// ApiError type alias for compatibility with ECC infra crates
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ApiError {
    pub code: String,
    pub message: String,
}

impl ApiError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn ecomm(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(code, message)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

/// Conversion trait for external errors into KernelError
pub trait IntoKernelError {
    fn into_kernel_error(self, context: &str) -> KernelError;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_code_http_status() {
        assert_eq!(ErrorCode::AuthInvalidCredentials.http_status(), 401);
        assert_eq!(ErrorCode::ResourceNotFound.http_status(), 404);
        assert_eq!(ErrorCode::ResourceConflict.http_status(), 409);
        assert_eq!(ErrorCode::ValidationInvalidInput.http_status(), 400);
        assert_eq!(ErrorCode::NetworkTimeout.http_status(), 503);
        assert_eq!(ErrorCode::InternalUnexpected.http_status(), 500);
    }

    #[test]
    fn kernel_error_creation() {
        let err = KernelError::new(ErrorCode::ResourceNotFound, "user not found");
        assert_eq!(err.code, ErrorCode::ResourceNotFound);
        assert_eq!(err.message, "user not found");
        assert!(err.details.is_none());
    }

    #[test]
    fn kernel_error_with_details() {
        let err = KernelError::new(ErrorCode::ValidationInvalidInput, "bad input")
            .with_details(serde_json::json!({"field": "email", "reason": "invalid format"}));
        assert!(err.details.is_some());
    }

    #[test]
    fn kernel_error_not_found() {
        let err = KernelError::not_found("User", "user-123");
        assert_eq!(err.code, ErrorCode::ResourceNotFound);
        assert!(err.message.contains("user-123"));
    }

    #[test]
    fn kernel_error_display() {
        let err = KernelError::new(ErrorCode::AuthTokenExpired, "token expired");
        let s = format!("{}", err);
        assert!(s.contains("auth_token_expired"));
        assert!(s.contains("token expired"));
    }
}
