//! Data gate — verifies data schema is at the expected version.
//!
//! After a slot switch, the data partition's schema version must match what
//! the new image expects. If the bundle included a migration, it should have
//! run during the `MigratingData` phase. This gate confirms the migration
//! landed by reading the schema version stamp.

use agentos_update_core::error::UpdateErrorCode;
use agentos_update_core::status::HealthGateResult;

use async_trait::async_trait;

use super::{HealthGate, HealthGateError};

/// Default path to the data schema version stamp.
const DEFAULT_SCHEMA_PATH: &str = "/var/lib/agentx/data-schema.json";

/// Data schema validation gate.
pub struct DataGate {
    schema_path: String,
    expected_schema: Option<u32>,
}

impl Default for DataGate {
    fn default() -> Self {
        Self {
            schema_path: DEFAULT_SCHEMA_PATH.to_string(),
            expected_schema: None,
        }
    }
}

impl DataGate {
    /// Construct with a specific expected schema version.
    pub fn with_expected_schema(expected: u32) -> Self {
        Self {
            schema_path: DEFAULT_SCHEMA_PATH.to_string(),
            expected_schema: Some(expected),
        }
    }
}

#[async_trait]
impl HealthGate for DataGate {
    fn name(&self) -> &'static str {
        "data"
    }

    fn error_code(&self) -> UpdateErrorCode {
        UpdateErrorCode::MigrationFailed
    }

    async fn check(&self) -> Result<HealthGateResult, HealthGateError> {
        let content = tokio::fs::read_to_string(&self.schema_path).await;

        match content {
            Ok(json) => {
                // Parse the schema version from the stamp file.
                let parsed: serde_json::Value = serde_json::from_str(&json).map_err(|e| {
                    HealthGateError::new(
                        UpdateErrorCode::SchemaMismatch,
                        format!("invalid schema stamp at {}: {e}", self.schema_path),
                    )
                })?;

                let current = parsed
                    .get("version")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as u32)
                    .ok_or_else(|| {
                        HealthGateError::new(
                            UpdateErrorCode::SchemaMismatch,
                            format!("schema stamp at {} has no 'version' field", self.schema_path),
                        )
                    })?;

                if let Some(expected) = self.expected_schema {
                    if current != expected {
                        return Err(HealthGateError::new(
                            UpdateErrorCode::SchemaMismatch,
                            format!("data schema mismatch: expected {expected}, got {current}"),
                        ));
                    }
                }

                Ok(HealthGateResult {
                    gate_name: "data".into(),
                    passed: true,
                    detail: Some(format!("data schema version {current}")),
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // No schema stamp file — this is expected on first boot or if
                // no migration was needed. Pass with a note.
                Ok(HealthGateResult {
                    gate_name: "data".into(),
                    passed: true,
                    detail: Some("no schema stamp found (first boot or no migration)".into()),
                })
            }
            Err(e) => Err(HealthGateError::new(
                UpdateErrorCode::MigrationFailed,
                format!("cannot read schema stamp at {}: {e}", self.schema_path),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_gate_name() {
        assert_eq!(DataGate::default().name(), "data");
    }

    #[test]
    fn data_gate_error_code() {
        assert_eq!(DataGate::default().error_code(), UpdateErrorCode::MigrationFailed);
    }
}
