use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialHandoffAction {
    Materialize,
    Rotate,
    Revoke,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CredentialHandoffRequest {
    pub credential_ref: String,
    pub secret_kind: String,
    pub secret_material: Option<String>,
    pub action: CredentialHandoffAction,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CredentialHandoffReceipt {
    pub receipt_id: String,
    pub credential_ref: String,
    pub action: CredentialHandoffAction,
    pub status: String,
    pub plaintext_persisted: bool,
    pub source: String,
    pub evidence_refs: Vec<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum CredentialHandoffError {
    #[error("enterprise-os credential_ref is required")]
    InvalidCredentialRef,
    #[error("secret material is required for materialize or rotate")]
    MissingSecretMaterial,
}



#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_handoff_error_variants_are_correct() {
        let e = CredentialHandoffError::InvalidCredentialRef;
        assert!(e.to_string().contains("enterprise-os"));
        let e2 = CredentialHandoffError::MissingSecretMaterial;
        assert!(e2.to_string().contains("secret material"));
    }
}
