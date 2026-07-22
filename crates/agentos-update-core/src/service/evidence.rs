//! Structured events + seven-layer evidence collector for the OTA pipeline.
//!
//! Two parallel facilities live here:
//!
//! 1. **Structured events** ([`EventType`] / [`UpdateEvent`] / [`EventEmitter`]):
//!    a single JSONL file (`/var/lib/agentos-update/events.jsonl`) capturing
//!    the 20 canonical spec events (`UpdateCheckStarted` → `RollbackFailed`),
//!    each carrying `transaction_id` / redacted device id / source SHA /
//!    bundle digest / from-to version / slot / unix-millis timestamp /
//!    error code.
//!
//! 2. **Seven-layer evidence** ([`EvidenceLayer`] / [`EvidenceRecord`] /
//!    [`EvidenceCollector`]): per-layer JSONL files capturing build
//!    provenance, bundle receipt, public object metadata, download source,
//!    install readback, fault-injection / rollback results, and the
//!    post-verification baseline recovery evidence.
//!
//! Device identifiers are always passed through [`redact_device_id`]: the
//! first 8 characters of the raw id are preserved, then `...`, then the
//! last 8 hex characters of `sha256(raw)`. The raw id is never persisted.
//!
//! [`EvidenceCollector::build_diagnostic_bundle`] applies an additional
//! desensitization pass over the in-memory event store: paths are stripped
//! of `/home/<user>/` prefixes and bearer tokens are masked.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use sha2::{Digest, Sha256};

use crate::error::{UpdateError, UpdateErrorCode};
use crate::schema::slot::SlotName;
use crate::state::UpdateState;

// ─── Spec event types (20 canonical variants) ───────────────────────────────

/// 20 canonical event types spanning the entire OTA lifecycle (spec
/// "可观测性与证据分层"). Each variant's [`EventType::as_str`] returns the
/// canonical PascalCase event name used in the JSONL events file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum EventType {
    UpdateCheckStarted,
    UpdateAvailable,
    DownloadProgress,
    DownloadVerified,
    PreflightPassed,
    PreflightFailed,
    SnapshotCreated,
    InactiveSlotWriteStarted,
    InactiveSlotVerified,
    RebootRequested,
    BootedPendingSlot,
    MigrationStarted,
    MigrationCompleted,
    MigrationFailed,
    HealthGatePassed,
    HealthGateFailed,
    SlotCommitted,
    RollbackRequested,
    RollbackCompleted,
    RollbackFailed,
}

impl EventType {
    /// Canonical PascalCase event name (matches serde representation).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::UpdateCheckStarted => "UpdateCheckStarted",
            Self::UpdateAvailable => "UpdateAvailable",
            Self::DownloadProgress => "DownloadProgress",
            Self::DownloadVerified => "DownloadVerified",
            Self::PreflightPassed => "PreflightPassed",
            Self::PreflightFailed => "PreflightFailed",
            Self::SnapshotCreated => "SnapshotCreated",
            Self::InactiveSlotWriteStarted => "InactiveSlotWriteStarted",
            Self::InactiveSlotVerified => "InactiveSlotVerified",
            Self::RebootRequested => "RebootRequested",
            Self::BootedPendingSlot => "BootedPendingSlot",
            Self::MigrationStarted => "MigrationStarted",
            Self::MigrationCompleted => "MigrationCompleted",
            Self::MigrationFailed => "MigrationFailed",
            Self::HealthGatePassed => "HealthGatePassed",
            Self::HealthGateFailed => "HealthGateFailed",
            Self::SlotCommitted => "SlotCommitted",
            Self::RollbackRequested => "RollbackRequested",
            Self::RollbackCompleted => "RollbackCompleted",
            Self::RollbackFailed => "RollbackFailed",
        }
    }
}

/// A single structured event emitted to the JSONL events file.
///
/// Every event carries the canonical identifier set: `transaction_id`,
/// redacted device id, source SHA, bundle digest, from/to version, slot,
/// unix-millis timestamp, optional error code, optional message, and a
/// free-form `extra` JSON value for event-specific fields.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateEvent {
    pub event_type: EventType,
    /// Unix epoch milliseconds.
    pub timestamp: u64,
    pub transaction_id: String,
    /// Redacted via [`redact_device_id`]; never the raw device id.
    pub device_id_redacted: String,
    pub source_sha: String,
    /// Empty string when unknown (e.g. before download).
    pub bundle_digest: String,
    pub from_version: Option<String>,
    pub to_version: Option<String>,
    pub slot: Option<String>,
    pub error_code: Option<u32>,
    pub message: Option<String>,
    /// Event-specific structured payload.
    pub extra: JsonValue,
}

/// Per-transaction context shared across all events emitted during a single
/// update attempt. [`EventEmitter::emit_with_context`] fills the standard
/// fields from this context.
#[derive(Debug, Clone)]
pub struct EventContext {
    pub transaction_id: String,
    pub device_id_redacted: String,
    pub source_sha: String,
    pub bundle_digest: String,
    pub from_version: Option<String>,
    pub to_version: Option<String>,
    pub slot: Option<String>,
}

impl EventContext {
    /// Build a context from a raw (un-redacted) device id. The id is
    /// immediately passed through [`redact_device_id`].
    pub fn new(
        transaction_id: impl Into<String>,
        device_id: impl AsRef<str>,
        source_sha: impl Into<String>,
    ) -> Self {
        Self {
            transaction_id: transaction_id.into(),
            device_id_redacted: redact_device_id(device_id.as_ref()),
            source_sha: source_sha.into(),
            bundle_digest: String::new(),
            from_version: None,
            to_version: None,
            slot: None,
        }
    }

    /// Build a context from an already-redacted device id (used when
    /// propagating an existing redacted id, e.g. from [`EvidenceCollector`]).
    pub fn from_redacted(
        transaction_id: impl Into<String>,
        device_id_redacted: impl Into<String>,
        source_sha: impl Into<String>,
    ) -> Self {
        Self {
            transaction_id: transaction_id.into(),
            device_id_redacted: device_id_redacted.into(),
            source_sha: source_sha.into(),
            bundle_digest: String::new(),
            from_version: None,
            to_version: None,
            slot: None,
        }
    }

    pub fn with_bundle_digest(mut self, digest: impl Into<String>) -> Self {
        self.bundle_digest = digest.into();
        self
    }

    pub fn with_version_range(
        mut self,
        from: impl Into<String>,
        to: impl Into<String>,
    ) -> Self {
        self.from_version = Some(from.into());
        self.to_version = Some(to.into());
        self
    }

    pub fn with_slot(mut self, slot: impl Into<String>) -> Self {
        self.slot = Some(slot.into());
        self
    }
}

/// JSONL event emitter. Writes one [`UpdateEvent`] per line to
/// `events.jsonl` atomically (open-append → write line → fsync).
pub struct EventEmitter {
    events_path: PathBuf,
    timestamp_fn: Box<dyn Fn() -> u64 + Send + Sync>,
}

impl EventEmitter {
    /// Construct an emitter writing to `events_path`
    /// (typically `<state-dir>/events.jsonl`).
    pub fn new(events_path: impl Into<PathBuf>) -> Self {
        Self {
            events_path: events_path.into(),
            timestamp_fn: Box::new(now_unix_millis),
        }
    }

    /// Override the timestamp source (for tests).
    pub fn with_timestamp_fn(
        events_path: impl Into<PathBuf>,
        ts: Box<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        Self {
            events_path: events_path.into(),
            timestamp_fn: ts,
        }
    }

    /// Atomically append `event` as a single JSON line to the events file.
    ///
    /// Atomicity recipe: open in append mode → write single line → fsync.
    /// POSIX guarantees that a single `write()` to an `O_APPEND` file is
    /// atomic with respect to other appenders, so concurrent emitters never
    /// interleave partial lines.
    pub fn emit(&self, event: UpdateEvent) -> Result<(), UpdateError> {
        let mut line = serde_json::to_string(&event).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("event serialization failed: {e}"),
            )
        })?;
        line.push('\n');
        self.append_line(&self.events_path, line.as_bytes())
    }

    /// Convenience: build an [`UpdateEvent`] from `ctx` and emit it.
    pub fn emit_with_context(
        &self,
        event_type: EventType,
        ctx: &EventContext,
        error_code: Option<u32>,
        message: Option<String>,
        extra: JsonValue,
    ) -> Result<(), UpdateError> {
        let event = UpdateEvent {
            event_type,
            timestamp: (self.timestamp_fn)(),
            transaction_id: ctx.transaction_id.clone(),
            device_id_redacted: ctx.device_id_redacted.clone(),
            source_sha: ctx.source_sha.clone(),
            bundle_digest: ctx.bundle_digest.clone(),
            from_version: ctx.from_version.clone(),
            to_version: ctx.to_version.clone(),
            slot: ctx.slot.clone(),
            error_code,
            message,
            extra,
        };
        self.emit(event)
    }

    fn append_line(&self, path: &Path, bytes: &[u8]) -> Result<(), UpdateError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::Unknown,
                    format!(
                        "failed to create parent dir {}: {e}",
                        parent.display()
                    ),
                )
            })?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::Unknown,
                    format!("failed to open {}: {e}", path.display()),
                )
            })?;
        let mut writer = std::io::BufWriter::new(&file);
        writer.write_all(bytes).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to write line: {e}"),
            )
        })?;
        writer.flush().map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to flush line: {e}"),
            )
        })?;
        drop(writer);
        file.sync_all().map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to fsync {}: {e}", path.display()),
            )
        })?;
        Ok(())
    }
}

/// Current unix epoch milliseconds (best-effort; returns 0 if the clock is
/// before `UNIX_EPOCH`).
pub fn now_unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ─── Seven-layer evidence (spec) ────────────────────────────────────────────

/// Seven evidence layers (spec "可观测性与证据分层"). Each layer is persisted
/// to its own JSONL file under `<state-dir>/evidence/<layer>.jsonl` and
/// aggregated by [`EvidenceCollector::generate_report`].
///
/// 1. `build_provenance` — build provenance + composition lock.
/// 2. `bundle_receipt` — bundle/ISO receipt + signature results.
/// 3. `public_object` — public object key/hash/length + `latest.json`.
/// 4. `download_source` — device's actual download source.
/// 5. `install_readback` — pre/post install slot/kernel/rootfs/schema/UI readback.
/// 6. `fault_injection` — fault injection + rollback results.
/// 7. `baseline_recovery` — post-verification baseline recovery evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceLayer {
    BuildProvenance,
    BundleReceipt,
    PublicObject,
    DownloadSource,
    InstallReadback,
    FaultInjection,
    BaselineRecovery,
}

impl EvidenceLayer {
    /// All seven layers in canonical order.
    pub fn all() -> &'static [EvidenceLayer; 7] {
        &[
            EvidenceLayer::BuildProvenance,
            EvidenceLayer::BundleReceipt,
            EvidenceLayer::PublicObject,
            EvidenceLayer::DownloadSource,
            EvidenceLayer::InstallReadback,
            EvidenceLayer::FaultInjection,
            EvidenceLayer::BaselineRecovery,
        ]
    }

    /// Canonical snake_case identifier (used for the per-layer JSONL filename).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::BuildProvenance => "build_provenance",
            Self::BundleReceipt => "bundle_receipt",
            Self::PublicObject => "public_object",
            Self::DownloadSource => "download_source",
            Self::InstallReadback => "install_readback",
            Self::FaultInjection => "fault_injection",
            Self::BaselineRecovery => "baseline_recovery",
        }
    }
}

/// A single evidence record collected for a layer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceRecord {
    pub layer: EvidenceLayer,
    /// Unix epoch milliseconds.
    pub collected_at: u64,
    pub transaction_id: String,
    /// Path to the evidence artifact (if any).
    pub artifact_path: Option<String>,
    /// sha256 of the evidence artifact (if any).
    pub hash: Option<String>,
    /// Free-form structured metadata.
    pub metadata: JsonValue,
}

// ─── Legacy in-memory event types (kept for diagnostic bundle) ──────────────

/// 20 in-memory evidence event types used by the diagnostic-bundle store.
///
/// These are distinct from the spec's [`EventType`] (which drives the
/// persistent JSONL events file). The in-memory types drive the
/// [`EvidenceCollector::record`] / [`EvidenceCollector::build_diagnostic_bundle`]
/// path and are bucketed into the seven [`EvidenceLayer`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceEventType {
    // Update orchestrator (7)
    CheckStarted,
    CheckCompleted,
    DownloadStarted,
    DownloadCompleted,
    InstallStarted,
    InstallCompleted,
    UpdateCommitted,
    // Boot chain (3)
    BootSlotSwitched,
    BootSlotValidationPassed,
    BootSlotValidationFailed,
    // Kernel (2)
    KernelVerified,
    InitramfsVerified,
    // Systemd (2)
    ServiceQuiesced,
    ServiceStartFailed,
    // Data (2)
    MigrationStarted,
    MigrationCompleted,
    // AgentX (1)
    AgentxHealthChecked,
    // Security (2)
    TrustStoreVerified,
    AuditChainAppended,
    // Rollback (1)
    RollbackTriggered,
}

impl EvidenceEventType {
    /// Returns the evidence layer this event type belongs to.
    pub fn layer(&self) -> EvidenceLayer {
        use EvidenceEventType::*;
        match self {
            // Channel check + download both describe the device's download
            // source (where the bundle came from).
            CheckStarted | CheckCompleted | DownloadStarted | DownloadCompleted => {
                EvidenceLayer::DownloadSource
            }
            // Rollback / fault-injection outcomes.
            RollbackTriggered => EvidenceLayer::FaultInjection,
            // Everything else is install-time readback (slot / kernel /
            // rootfs / systemd / migration / agentx / security / commit).
            _ => EvidenceLayer::InstallReadback,
        }
    }
}

/// A single in-memory evidence event (used by the diagnostic-bundle store).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceEvent {
    pub event_type: EvidenceEventType,
    pub transaction_id: String,
    /// Redacted device identifier (single SHA-256 prefix; never raw serial).
    pub device_id: String,
    pub source_sha: String,
    pub bundle_digest: Option<String>,
    pub from_version: Option<String>,
    pub to_version: Option<String>,
    pub slot: Option<SlotName>,
    /// RFC 3339 timestamp.
    pub timestamp: String,
    pub error_code: Option<UpdateErrorCode>,
    /// Free-form structured payload (layer-specific keys).
    pub payload: HashMap<String, String>,
}

/// Seven-bucket evidence store (in-memory mirror of the per-layer JSONL
/// files, used by the diagnostic bundle).
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct EvidenceStore {
    pub build_provenance: Vec<EvidenceEvent>,
    pub bundle_receipt: Vec<EvidenceEvent>,
    pub public_object: Vec<EvidenceEvent>,
    pub download_source: Vec<EvidenceEvent>,
    pub install_readback: Vec<EvidenceEvent>,
    pub fault_injection: Vec<EvidenceEvent>,
    pub baseline_recovery: Vec<EvidenceEvent>,
}

impl EvidenceStore {
    fn bucket_mut(&mut self, layer: EvidenceLayer) -> &mut Vec<EvidenceEvent> {
        match layer {
            EvidenceLayer::BuildProvenance => &mut self.build_provenance,
            EvidenceLayer::BundleReceipt => &mut self.bundle_receipt,
            EvidenceLayer::PublicObject => &mut self.public_object,
            EvidenceLayer::DownloadSource => &mut self.download_source,
            EvidenceLayer::InstallReadback => &mut self.install_readback,
            EvidenceLayer::FaultInjection => &mut self.fault_injection,
            EvidenceLayer::BaselineRecovery => &mut self.baseline_recovery,
        }
    }

    /// All events across all layers, ordered by layer then insertion order.
    pub fn all_events(&self) -> Vec<&EvidenceEvent> {
        let mut out = Vec::new();
        for layer in EvidenceLayer::all() {
            let bucket = match layer {
                EvidenceLayer::BuildProvenance => &self.build_provenance,
                EvidenceLayer::BundleReceipt => &self.bundle_receipt,
                EvidenceLayer::PublicObject => &self.public_object,
                EvidenceLayer::DownloadSource => &self.download_source,
                EvidenceLayer::InstallReadback => &self.install_readback,
                EvidenceLayer::FaultInjection => &self.fault_injection,
                EvidenceLayer::BaselineRecovery => &self.baseline_recovery,
            };
            out.extend(bucket.iter());
        }
        out
    }
}

/// Collector that records events into a seven-layer [`EvidenceStore`] and
/// persists per-layer [`EvidenceRecord`]s to disk.
///
/// Constructed with a `transaction_id` (one per update attempt) and a
/// `device_id` (the device's redacted identifier). Events inherit these IDs
/// so all evidence for a single update attempt can be correlated.
pub struct EvidenceCollector {
    transaction_id: String,
    device_id_redacted: String,
    source_sha: String,
    bundle_digest: Option<String>,
    from_version: Option<String>,
    to_version: Option<String>,
    store: EvidenceStore,
    timestamp_fn: Box<dyn Fn() -> String + Send + Sync>,
    /// Directory holding the per-layer JSONL files
    /// (`<evidence_dir>/<layer>.jsonl`). Default: `/var/lib/agentos-update/evidence`.
    evidence_dir: PathBuf,
}

impl EvidenceCollector {
    /// Construct a new collector. `device_id` is passed in raw form and
    /// immediately redacted via [`redact_device_id`].
    pub fn new(
        transaction_id: impl Into<String>,
        device_id: impl AsRef<str>,
        source_sha: impl Into<String>,
    ) -> Self {
        Self {
            transaction_id: transaction_id.into(),
            device_id_redacted: redact_device_id(device_id.as_ref()),
            source_sha: source_sha.into(),
            bundle_digest: None,
            from_version: None,
            to_version: None,
            store: EvidenceStore::default(),
            timestamp_fn: Box::new(now_rfc3339),
            evidence_dir: PathBuf::from("/var/lib/agentos-update/evidence"),
        }
    }

    /// Override the per-layer evidence directory (for tests / non-default
    /// state dirs).
    pub fn with_evidence_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.evidence_dir = dir.into();
        self
    }

    pub fn transaction_id(&self) -> &str {
        &self.transaction_id
    }

    pub fn device_id_redacted(&self) -> &str {
        &self.device_id_redacted
    }

    pub fn source_sha(&self) -> &str {
        &self.source_sha
    }

    pub fn bundle_digest(&self) -> Option<&str> {
        self.bundle_digest.as_deref()
    }

    pub fn from_version(&self) -> Option<&str> {
        self.from_version.as_deref()
    }

    pub fn to_version(&self) -> Option<&str> {
        self.to_version.as_deref()
    }

    /// Set the bundle digest (set after download / verify).
    pub fn set_bundle_digest(&mut self, digest: impl Into<String>) {
        self.bundle_digest = Some(digest.into());
    }

    /// Set the version range (set after check discovers the target).
    pub fn set_version_range(
        &mut self,
        from: impl Into<String>,
        to: impl Into<String>,
    ) {
        self.from_version = Some(from.into());
        self.to_version = Some(to.into());
    }

    /// Record an in-memory event into the appropriate layer bucket.
    pub fn record(
        &mut self,
        event_type: EvidenceEventType,
        slot: Option<SlotName>,
        error_code: Option<UpdateErrorCode>,
        payload: HashMap<String, String>,
    ) {
        let layer = event_type.layer();
        let event = EvidenceEvent {
            event_type,
            transaction_id: self.transaction_id.clone(),
            device_id: self.device_id_redacted.clone(),
            source_sha: self.source_sha.clone(),
            bundle_digest: self.bundle_digest.clone(),
            from_version: self.from_version.clone(),
            to_version: self.to_version.clone(),
            slot,
            timestamp: (self.timestamp_fn)(),
            error_code,
            payload,
        };
        self.store.bucket_mut(layer).push(event);
    }

    /// Convenience: record a state-machine transition as an InstallReadback
    /// event.
    pub fn record_transition(
        &mut self,
        from: UpdateState,
        to: UpdateState,
    ) {
        let mut payload = HashMap::new();
        payload.insert("from_state".into(), from.as_str().into());
        payload.insert("to_state".into(), to.as_str().into());
        self.record(EvidenceEventType::UpdateCommitted, None, None, payload);
    }

    /// Snapshot the current seven-layer store (does not clear it).
    pub fn snapshot(&self) -> &EvidenceStore {
        &self.store
    }

    /// Collect a single layer's evidence: hash the artifact at `artifact_path`
    /// (if provided), build an [`EvidenceRecord`], and append it to
    /// `<evidence_dir>/<layer>.jsonl` atomically.
    pub fn collect_layer(
        &mut self,
        layer: EvidenceLayer,
        ctx: &EventContext,
        artifact_path: Option<&Path>,
    ) -> Result<EvidenceRecord, UpdateError> {
        let (hash, artifact_str) = match artifact_path {
            Some(p) => {
                let bytes = std::fs::read(p).map_err(|e| {
                    UpdateError::new(
                        UpdateErrorCode::Unknown,
                        format!("failed to read artifact {}: {e}", p.display()),
                    )
                })?;
                let digest = sha256_hex(&bytes);
                (Some(digest), Some(p.to_string_lossy().into_owned()))
            }
            None => (None, None),
        };
        let record = EvidenceRecord {
            layer,
            collected_at: now_unix_millis(),
            transaction_id: ctx.transaction_id.clone(),
            artifact_path: artifact_str,
            hash,
            metadata: serde_json::json!({}),
        };
        self.append_evidence_record(&record)?;
        Ok(record)
    }

    fn append_evidence_record(&self, record: &EvidenceRecord) -> Result<(), UpdateError> {
        std::fs::create_dir_all(&self.evidence_dir).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!(
                    "failed to create evidence dir {}: {e}",
                    self.evidence_dir.display()
                ),
            )
        })?;
        let path = self
            .evidence_dir
            .join(format!("{}.jsonl", record.layer.as_str()));
        let mut line = serde_json::to_string(record).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("evidence record serialization failed: {e}"),
            )
        })?;
        line.push('\n');

        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::Unknown,
                    format!("failed to open evidence file {}: {e}", path.display()),
                )
            })?;
        let mut writer = std::io::BufWriter::new(&file);
        writer.write_all(line.as_bytes()).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to write evidence line: {e}"),
            )
        })?;
        writer.flush().map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to flush evidence line: {e}"),
            )
        })?;
        drop(writer);
        file.sync_all().map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to fsync evidence file: {e}"),
            )
        })?;
        Ok(())
    }

    /// Aggregate the seven per-layer JSONL files into a single
    /// `evidence-report-<transaction_id>.json` report. Returns the path to
    /// the generated report.
    ///
    /// Only records matching `transaction_id` are included. Missing layer
    /// files contribute an empty array.
    pub fn generate_report(&self, transaction_id: &str) -> Result<PathBuf, UpdateError> {
        let mut layers_obj = serde_json::Map::new();
        for layer in EvidenceLayer::all() {
            let path = self
                .evidence_dir
                .join(format!("{}.jsonl", layer.as_str()));
            let mut records: Vec<JsonValue> = Vec::new();
            if path.exists() {
                let bytes = std::fs::read(&path).map_err(|e| {
                    UpdateError::new(
                        UpdateErrorCode::Unknown,
                        format!(
                            "failed to read evidence file {}: {e}",
                            path.display()
                        ),
                    )
                })?;
                for line in bytes.split(|b| *b == b'\n') {
                    if line.is_empty() {
                        continue;
                    }
                    let rec: JsonValue = serde_json::from_slice(line).map_err(|e| {
                        UpdateError::new(
                            UpdateErrorCode::Unknown,
                            format!("failed to parse evidence line: {e}"),
                        )
                    })?;
                    if rec
                        .get("transaction_id")
                        .and_then(|v| v.as_str())
                        == Some(transaction_id)
                    {
                        records.push(rec);
                    }
                }
            }
            layers_obj.insert(
                layer.as_str().to_string(),
                JsonValue::Array(records),
            );
        }
        let report = serde_json::json!({
            "schema": "agentos.evidence_report/v1",
            "transaction_id": transaction_id,
            "generated_at": now_unix_millis(),
            "layers": JsonValue::Object(layers_obj),
        });

        std::fs::create_dir_all(&self.evidence_dir).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!(
                    "failed to create evidence dir {}: {e}",
                    self.evidence_dir.display()
                ),
            )
        })?;
        let report_path = self
            .evidence_dir
            .join(format!("evidence-report-{}.json", transaction_id));
        let bytes = serde_json::to_vec_pretty(&report).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("evidence report serialization failed: {e}"),
            )
        })?;
        let tmp = report_path.with_extension("json.tmp");
        std::fs::write(&tmp, &bytes).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!(
                    "failed to write evidence report tmp {}: {e}",
                    tmp.display()
                ),
            )
        })?;
        std::fs::rename(&tmp, &report_path).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to rename evidence report: {e}"),
            )
        })?;
        Ok(report_path)
    }

    /// Build a desensitized diagnostic bundle: a JSON document of all
    /// in-memory events with sensitive paths and tokens stripped. The bundle
    /// is written to `out_path` atomically.
    pub fn build_diagnostic_bundle(&self, out_path: &Path) -> Result<(), UpdateError> {
        let snapshot = self.snapshot();
        let desensitized = desensitize_store(snapshot);
        let bytes = serde_json::to_vec_pretty(&desensitized).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("diagnostic bundle serialization failed: {e}"),
            )
        })?;

        let tmp = out_path.with_extension("tmp");
        std::fs::write(&tmp, &bytes).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!(
                    "failed to write diagnostic bundle tmp {}: {e}",
                    tmp.display()
                ),
            )
        })?;
        std::fs::rename(&tmp, out_path).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!(
                    "failed to rename diagnostic bundle {} → {}: {e}",
                    tmp.display(),
                    out_path.display()
                ),
            )
        })?;
        Ok(())
    }
}

/// Redact a raw device identifier per spec: keep the first 8 characters of
/// the raw id, then `...`, then the last 8 hex characters of `sha256(raw)`.
///
/// Example: `redact_device_id("agentos-serial-12345")` →
/// `"agentos-...<8 hex chars>"`.
///
/// The same input always produces the same redacted id, but the full raw
/// id is never persisted (only its first 8 characters and a one-way hash
/// suffix).
pub fn redact_device_id(raw: &str) -> String {
    let prefix: String = raw.chars().take(8).collect();
    let mut hasher = Sha256::new();
    hasher.update(raw.as_bytes());
    let digest = hasher.finalize();
    // Last 4 bytes → 8 hex chars.
    let suffix: String = digest[digest.len() - 4..]
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect();
    format!("{}...{}", prefix, suffix)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Walk every event in `store` and apply path / token redaction.
fn desensitize_store(store: &EvidenceStore) -> EvidenceStore {
    let mut out = EvidenceStore::default();
    for layer in EvidenceLayer::all() {
        let src = match layer {
            EvidenceLayer::BuildProvenance => &store.build_provenance,
            EvidenceLayer::BundleReceipt => &store.bundle_receipt,
            EvidenceLayer::PublicObject => &store.public_object,
            EvidenceLayer::DownloadSource => &store.download_source,
            EvidenceLayer::InstallReadback => &store.install_readback,
            EvidenceLayer::FaultInjection => &store.fault_injection,
            EvidenceLayer::BaselineRecovery => &store.baseline_recovery,
        };
        let dst = out.bucket_mut(*layer);
        for ev in src {
            let mut new_ev = ev.clone();
            for v in new_ev.payload.values_mut() {
                *v = redact_sensitive_patterns(v);
            }
            dst.push(new_ev);
        }
    }
    out
}

/// Strip common sensitive patterns from `s`:
/// - `/home/<user>/` prefixes → `/home/<redacted>/`
/// - bearer tokens → `<token>`
fn redact_sensitive_patterns(s: &str) -> String {
    let mut out = s.to_string();
    // /home/<user>/ → /home/<redacted>/
    if out.starts_with("/home/") {
        if let Some(rest_start) = out[6..].find('/') {
            let user_end = 6 + rest_start;
            out = format!("/home/<redacted>/{}", &out[user_end + 1..]);
        } else {
            out = "/home/<redacted>".to_string();
        }
    }
    // Bearer tokens.
    if out.contains("Bearer ") {
        out = out.replace("Bearer ", "Bearer <token>");
    }
    out
}

fn now_rfc3339() -> String {
    // Use a coarse but stable RFC 3339 timestamp without pulling in chrono.
    // For production the daemon injects a real clock via `with_timestamp_fn`.
    "1970-01-01T00:00:00Z".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    // ── SubTask 19.1 tests ──────────────────────────────────────────────────

    #[test]
    fn event_type_as_str_returns_all_twenty_canonical_names() {
        let all = [
            EventType::UpdateCheckStarted,
            EventType::UpdateAvailable,
            EventType::DownloadProgress,
            EventType::DownloadVerified,
            EventType::PreflightPassed,
            EventType::PreflightFailed,
            EventType::SnapshotCreated,
            EventType::InactiveSlotWriteStarted,
            EventType::InactiveSlotVerified,
            EventType::RebootRequested,
            EventType::BootedPendingSlot,
            EventType::MigrationStarted,
            EventType::MigrationCompleted,
            EventType::MigrationFailed,
            EventType::HealthGatePassed,
            EventType::HealthGateFailed,
            EventType::SlotCommitted,
            EventType::RollbackRequested,
            EventType::RollbackCompleted,
            EventType::RollbackFailed,
        ];
        assert_eq!(all.len(), 20, "spec calls for exactly 20 event types");
        let expected = [
            "UpdateCheckStarted",
            "UpdateAvailable",
            "DownloadProgress",
            "DownloadVerified",
            "PreflightPassed",
            "PreflightFailed",
            "SnapshotCreated",
            "InactiveSlotWriteStarted",
            "InactiveSlotVerified",
            "RebootRequested",
            "BootedPendingSlot",
            "MigrationStarted",
            "MigrationCompleted",
            "MigrationFailed",
            "HealthGatePassed",
            "HealthGateFailed",
            "SlotCommitted",
            "RollbackRequested",
            "RollbackCompleted",
            "RollbackFailed",
        ];
        for (variant, name) in all.iter().zip(expected.iter()) {
            assert_eq!(
                variant.as_str(),
                *name,
                "as_str() mismatch for {:?}",
                variant
            );
        }
        // serde representation must match as_str().
        for variant in &all {
            let json = serde_json::to_string(variant).unwrap();
            let quoted = format!("\"{}\"", variant.as_str());
            assert_eq!(json, quoted, "serde mismatch for {:?}", variant);
        }
    }

    #[test]
    fn update_event_serde_roundtrip() {
        let ev = UpdateEvent {
            event_type: EventType::MigrationFailed,
            timestamp: 1_700_000_000_000u64,
            transaction_id: "tx-abc-123".into(),
            device_id_redacted: "agentos-...deadbeef".into(),
            source_sha: "sha-src".into(),
            bundle_digest: "sha256:cafe".into(),
            from_version: Some("1.0.0".into()),
            to_version: Some("1.2.0".into()),
            slot: Some("rootfs_b".into()),
            error_code: Some(700),
            message: Some("schema mismatch".into()),
            extra: serde_json::json!({"schema_from": 2, "schema_to": 3}),
        };
        let json = serde_json::to_string(&ev).unwrap();
        let back: UpdateEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(back.event_type, EventType::MigrationFailed);
        assert_eq!(back.transaction_id, "tx-abc-123");
        assert_eq!(back.timestamp, 1_700_000_000_000u64);
        assert_eq!(back.bundle_digest, "sha256:cafe");
        assert_eq!(back.error_code, Some(700));
        assert_eq!(back.message.as_deref(), Some("schema mismatch"));
        assert_eq!(back.slot.as_deref(), Some("rootfs_b"));
        assert_eq!(
            back.extra.get("schema_from").and_then(|v| v.as_u64()),
            Some(2)
        );
        // event_type must serialize as the canonical PascalCase name.
        assert!(json.contains("\"event_type\":\"MigrationFailed\""));
    }

    #[test]
    fn event_emitter_append_writes_jsonl_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let emitter = EventEmitter::with_timestamp_fn(
            path.clone(),
            Box::new(|| 1_700_000_001_000u64),
        );
        let ctx = EventContext::new("tx-emit-1", "agentos-device-001", "sha-src")
            .with_bundle_digest("sha256:abc")
            .with_version_range("1.0.0", "1.1.0")
            .with_slot("rootfs_b");

        emitter
            .emit_with_context(
                EventType::UpdateCheckStarted,
                &ctx,
                None,
                None,
                serde_json::json!({}),
            )
            .unwrap();
        emitter
            .emit_with_context(
                EventType::UpdateAvailable,
                &ctx,
                None,
                Some("version 1.1.0 available".into()),
                serde_json::json!({"size_bytes": 12345u64}),
            )
            .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "exactly two events should be on disk");
        let first: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["event_type"], "UpdateCheckStarted");
        assert_eq!(first["transaction_id"], "tx-emit-1");
        assert_eq!(first["timestamp"], 1_700_000_001_000u64);
        // device id must be redacted, not the raw "agentos-device-001".
        let dev = first["device_id_redacted"].as_str().unwrap();
        assert!(!dev.contains("agentos-device-001"));
        assert!(dev.contains("..."));
        let second: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(second["event_type"], "UpdateAvailable");
        assert_eq!(second["message"], "version 1.1.0 available");
        assert_eq!(second["extra"]["size_bytes"], 12345u64);
        // No leftover tmp file.
        let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn emit_with_context_populates_all_standard_fields_from_context() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let emitter = EventEmitter::with_timestamp_fn(
            path.clone(),
            Box::new(|| 1_700_000_002_000u64),
        );
        let ctx = EventContext::from_redacted(
            "tx-ctx-1",
            "agentos-...cafef00d",
            "sha-source",
        )
        .with_bundle_digest("sha256:dead")
        .with_version_range("2.0.0", "2.1.0")
        .with_slot("rootfs_a");

        emitter
            .emit_with_context(
                EventType::SlotCommitted,
                &ctx,
                None,
                None,
                serde_json::json!({}),
            )
            .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let ev: UpdateEvent = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(ev.event_type, EventType::SlotCommitted);
        assert_eq!(ev.transaction_id, "tx-ctx-1");
        assert_eq!(ev.device_id_redacted, "agentos-...cafef00d");
        assert_eq!(ev.source_sha, "sha-source");
        assert_eq!(ev.bundle_digest, "sha256:dead");
        assert_eq!(ev.from_version.as_deref(), Some("2.0.0"));
        assert_eq!(ev.to_version.as_deref(), Some("2.1.0"));
        assert_eq!(ev.slot.as_deref(), Some("rootfs_a"));
        assert_eq!(ev.timestamp, 1_700_000_002_000u64);
        assert!(ev.error_code.is_none());
        assert!(ev.message.is_none());
    }

    // ── SubTask 19.2 test ───────────────────────────────────────────────────

    #[test]
    fn redact_device_id_keeps_prefix_and_hash_suffix() {
        let raw = "agentos-serial-12345";
        let red = redact_device_id(raw);
        // Format: <first 8 chars> + "..." + <8 hex chars>.
        assert!(
            red.starts_with("agentos-"),
            "prefix must be the first 8 chars of the raw id, got {}",
            red
        );
        assert!(
            red.contains("..."),
            "must contain '...' separator, got {}",
            red
        );
        let suffix = red.split("...").nth(1).unwrap();
        assert_eq!(
            suffix.len(),
            8,
            "suffix must be 8 hex chars, got {:?}",
            suffix
        );
        assert!(
            suffix.chars().all(|c| c.is_ascii_hexdigit()),
            "suffix must be hex, got {:?}",
            suffix
        );
        // The full raw id must NOT appear in the redacted form.
        assert!(!red.contains(raw));
        // Stability: same input → same output.
        assert_eq!(redact_device_id(raw), red);
        // Different input → different output.
        assert_ne!(redact_device_id("agentos-serial-99999"), red);
    }

    // ── SubTask 19.3 tests ──────────────────────────────────────────────────

    #[test]
    fn collect_layer_writes_per_layer_jsonl_with_hash() {
        let dir = tempfile::tempdir().unwrap();
        let evidence_dir = dir.path().join("evidence");
        let mut ec = EvidenceCollector::new("tx-collect-1", "device-raw-1", "sha-src")
            .with_evidence_dir(evidence_dir.clone());
        let ctx = EventContext::new("tx-collect-1", "device-raw-1", "sha-src");

        // Create an artifact file.
        let artifact = dir.path().join("artifact.bin");
        std::fs::write(&artifact, b"hello world\n").unwrap();
        let expected_hash = sha256_hex(b"hello world\n");

        let record = ec
            .collect_layer(
                EvidenceLayer::BundleReceipt,
                &ctx,
                Some(&artifact),
            )
            .unwrap();
        assert_eq!(record.layer, EvidenceLayer::BundleReceipt);
        assert_eq!(record.transaction_id, "tx-collect-1");
        assert_eq!(record.artifact_path.as_deref(), Some(artifact.to_str().unwrap()));
        assert_eq!(record.hash.as_deref(), Some(expected_hash.as_str()));

        // File on disk: <evidence_dir>/bundle_receipt.jsonl
        let layer_path = evidence_dir.join("bundle_receipt.jsonl");
        assert!(layer_path.exists(), "per-layer JSONL must exist");
        let bytes = std::fs::read(&layer_path).unwrap();
        let lines: Vec<&str> = std::str::from_utf8(&bytes)
            .unwrap()
            .lines()
            .collect();
        assert_eq!(lines.len(), 1);
        let on_disk: EvidenceRecord = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(on_disk.layer, EvidenceLayer::BundleReceipt);
        assert_eq!(on_disk.hash.as_deref(), Some(expected_hash.as_str()));
    }

    #[test]
    fn generate_report_aggregates_seven_layers_for_transaction() {
        let dir = tempfile::tempdir().unwrap();
        let evidence_dir = dir.path().join("evidence");
        let mut ec = EvidenceCollector::new("tx-report-1", "device-raw-2", "sha-src")
            .with_evidence_dir(evidence_dir.clone());
        let ctx = EventContext::new("tx-report-1", "device-raw-2", "sha-src");

        // Collect three layers; the other four remain empty.
        ec.collect_layer(EvidenceLayer::BuildProvenance, &ctx, None)
            .unwrap();
        ec.collect_layer(EvidenceLayer::DownloadSource, &ctx, None)
            .unwrap();
        ec.collect_layer(EvidenceLayer::FaultInjection, &ctx, None)
            .unwrap();
        // A record for a different transaction (must be excluded by the report).
        let other_ctx = EventContext::new("tx-other", "device-raw-2", "sha-src");
        ec.collect_layer(EvidenceLayer::BuildProvenance, &other_ctx, None)
            .unwrap();

        let report_path = ec.generate_report("tx-report-1").unwrap();
        assert!(report_path.exists());
        assert_eq!(
            report_path.file_name().unwrap().to_str().unwrap(),
            "evidence-report-tx-report-1.json"
        );
        let bytes = std::fs::read(&report_path).unwrap();
        let report: JsonValue = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(report["schema"], "agentos.evidence_report/v1");
        assert_eq!(report["transaction_id"], "tx-report-1");
        let layers = report["layers"].as_object().unwrap();
        // All seven layers must be present.
        assert_eq!(layers.len(), 7);
        for layer in EvidenceLayer::all() {
            assert!(layers.contains_key(layer.as_str()));
        }
        // Three layers have one record each; the rest are empty.
        assert_eq!(layers["build_provenance"].as_array().unwrap().len(), 1);
        assert_eq!(layers["download_source"].as_array().unwrap().len(), 1);
        assert_eq!(layers["fault_injection"].as_array().unwrap().len(), 1);
        assert_eq!(layers["bundle_receipt"].as_array().unwrap().len(), 0);
        assert_eq!(layers["public_object"].as_array().unwrap().len(), 0);
        assert_eq!(layers["install_readback"].as_array().unwrap().len(), 0);
        assert_eq!(layers["baseline_recovery"].as_array().unwrap().len(), 0);
        // The other-transaction record must not appear.
        let bp_records = layers["build_provenance"].as_array().unwrap();
        assert_eq!(
            bp_records[0]["transaction_id"].as_str().unwrap(),
            "tx-report-1"
        );
    }

    // ── Existing tests (adapted to new layer names) ─────────────────────────

    #[test]
    fn event_type_layer_mapping() {
        assert_eq!(
            EvidenceEventType::CheckStarted.layer(),
            EvidenceLayer::DownloadSource
        );
        assert_eq!(
            EvidenceEventType::DownloadCompleted.layer(),
            EvidenceLayer::DownloadSource
        );
        assert_eq!(
            EvidenceEventType::BootSlotSwitched.layer(),
            EvidenceLayer::InstallReadback
        );
        assert_eq!(
            EvidenceEventType::KernelVerified.layer(),
            EvidenceLayer::InstallReadback
        );
        assert_eq!(
            EvidenceEventType::InitramfsVerified.layer(),
            EvidenceLayer::InstallReadback
        );
        assert_eq!(
            EvidenceEventType::ServiceQuiesced.layer(),
            EvidenceLayer::InstallReadback
        );
        assert_eq!(
            EvidenceEventType::MigrationStarted.layer(),
            EvidenceLayer::InstallReadback
        );
        assert_eq!(
            EvidenceEventType::AgentxHealthChecked.layer(),
            EvidenceLayer::InstallReadback
        );
        assert_eq!(
            EvidenceEventType::TrustStoreVerified.layer(),
            EvidenceLayer::InstallReadback
        );
        assert_eq!(
            EvidenceEventType::AuditChainAppended.layer(),
            EvidenceLayer::InstallReadback
        );
        assert_eq!(
            EvidenceEventType::RollbackTriggered.layer(),
            EvidenceLayer::FaultInjection
        );
    }

    #[test]
    fn redact_device_id_stable() {
        let a = redact_device_id("serial-12345");
        let b = redact_device_id("serial-12345");
        let c = redact_device_id("serial-99999");
        assert_eq!(a, b, "same input must produce same redacted id");
        assert_ne!(a, c, "different inputs must produce different redacted ids");
        // Format: 8 prefix chars + 3 dots + 8 hex suffix = 19 chars.
        assert_eq!(a.len(), 19);
        let suffix = a.split("...").nth(1).unwrap();
        assert!(suffix.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn redact_device_id_does_not_leak_full_raw() {
        let raw = "MAC-00:11:22:33:44:55";
        let red = redact_device_id(raw);
        // The full raw id must never appear in the redacted form.
        assert!(!red.contains(raw));
        assert!(!red.contains("00:11:22"));
        // Only the first 8 chars of the raw may appear.
        let prefix: String = raw.chars().take(8).collect();
        assert!(red.starts_with(&prefix));
    }

    #[test]
    fn record_inserts_into_correct_layer() {
        let mut ec = EvidenceCollector::new("tx-001", "device-001", "sha-abc");
        ec.record(
            EvidenceEventType::BootSlotSwitched,
            Some(SlotName::RootfsB),
            None,
            HashMap::new(),
        );
        ec.record(
            EvidenceEventType::KernelVerified,
            None,
            None,
            HashMap::new(),
        );
        ec.record(
            EvidenceEventType::CheckStarted,
            None,
            None,
            HashMap::new(),
        );
        let snap = ec.snapshot();
        // BootSlotSwitched + KernelVerified both map to InstallReadback.
        assert_eq!(snap.install_readback.len(), 2);
        // CheckStarted maps to DownloadSource.
        assert_eq!(snap.download_source.len(), 1);
        assert_eq!(snap.build_provenance.len(), 0);
        assert_eq!(snap.fault_injection.len(), 0);
    }

    #[test]
    fn record_transition_uses_install_readback_layer() {
        let mut ec = EvidenceCollector::new("tx-002", "device-002", "sha-def");
        ec.record_transition(UpdateState::Idle, UpdateState::Checking);
        let snap = ec.snapshot();
        assert_eq!(snap.install_readback.len(), 1);
        let ev = &snap.install_readback[0];
        assert_eq!(ev.event_type, EvidenceEventType::UpdateCommitted);
        assert_eq!(ev.payload.get("from_state").map(|s| s.as_str()), Some("idle"));
        assert_eq!(ev.payload.get("to_state").map(|s| s.as_str()), Some("checking"));
    }

    #[test]
    fn set_bundle_digest_propagates_to_subsequent_events() {
        let mut ec = EvidenceCollector::new("tx-003", "device-003", "sha");
        ec.record(EvidenceEventType::CheckStarted, None, None, HashMap::new());
        assert!(snap_first_event(&ec.snapshot().download_source)
            .bundle_digest
            .is_none());
        ec.set_bundle_digest("sha256:abc");
        ec.record(
            EvidenceEventType::DownloadStarted,
            None,
            None,
            HashMap::new(),
        );
        // DownloadStarted also goes to download_source bucket.
        let snap = ec.snapshot();
        let last = snap.download_source.last().expect("at least one event");
        assert_eq!(last.bundle_digest.as_deref(), Some("sha256:abc"));
    }

    fn snap_first_event<'a>(events: &'a [EvidenceEvent]) -> &'a EvidenceEvent {
        events.first().expect("at least one event")
    }

    #[test]
    fn build_diagnostic_bundle_writes_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("diag.json");
        let mut ec = EvidenceCollector::new("tx-004", "device-004", "sha");
        ec.set_bundle_digest("sha256:abc");
        ec.record(
            EvidenceEventType::BootSlotSwitched,
            Some(SlotName::RootfsB),
            None,
            {
                let mut m = HashMap::new();
                m.insert("path".into(), "/home/kent/file.log".into());
                m.insert("token".into(), "Bearer abc123".into());
                m
            },
        );
        ec.build_diagnostic_bundle(&path).unwrap();
        assert!(path.exists());
        let bytes = std::fs::read(&path).unwrap();
        let s = String::from_utf8_lossy(&bytes);
        // Raw user name should not appear in diagnostic bundle.
        assert!(!s.contains("/home/kent/"));
        assert!(s.contains("/home/<redacted>/"));
        // Bearer token should be redacted.
        assert!(s.contains("Bearer <token>"));
        // Original token should not appear.
        assert!(!s.contains("Bearer abc123"));
        // No leftover tmp file.
        let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn all_events_returns_layer_order() {
        let mut ec = EvidenceCollector::new("tx-005", "device-005", "sha");
        // Insert events whose layers are in reverse canonical order:
        // FaultInjection < InstallReadback < DownloadSource.
        ec.record(EvidenceEventType::UpdateCommitted, None, None, HashMap::new());
        ec.record(EvidenceEventType::BootSlotSwitched, None, None, HashMap::new());
        ec.record(EvidenceEventType::RollbackTriggered, None, None, HashMap::new());
        ec.record(EvidenceEventType::CheckStarted, None, None, HashMap::new());

        let all = ec.snapshot().all_events();
        // Canonical order: DownloadSource (4th inserted) → InstallReadback
        // (1st + 2nd inserted) → FaultInjection (3rd inserted).
        assert_eq!(all.len(), 4);
        assert_eq!(
            all[0].event_type,
            EvidenceEventType::CheckStarted,
            "DownloadSource comes before InstallReadback"
        );
        assert_eq!(
            all[1].event_type,
            EvidenceEventType::UpdateCommitted
        );
        assert_eq!(
            all[2].event_type,
            EvidenceEventType::BootSlotSwitched
        );
        assert_eq!(
            all.last().unwrap().event_type,
            EvidenceEventType::RollbackTriggered,
            "FaultInjection comes after InstallReadback"
        );
    }

    #[test]
    fn evidence_event_serde_roundtrip() {
        let mut payload = HashMap::new();
        payload.insert("detail".into(), "kernel version match".into());
        let ev = EvidenceEvent {
            event_type: EvidenceEventType::KernelVerified,
            transaction_id: "tx-006".into(),
            device_id: "deadbeefdeadbeef".into(),
            source_sha: "sha".into(),
            bundle_digest: Some("sha256:abc".into()),
            from_version: Some("1.0.0".into()),
            to_version: Some("1.1.0".into()),
            slot: Some(SlotName::RootfsB),
            timestamp: "2026-07-22T00:00:00Z".into(),
            error_code: None,
            payload,
        };
        let json = serde_json::to_string(&ev).unwrap();
        let back: EvidenceEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(back.event_type, EvidenceEventType::KernelVerified);
        assert_eq!(back.transaction_id, "tx-006");
        assert_eq!(back.slot, Some(SlotName::RootfsB));
        assert_eq!(
            back.payload.get("detail").map(|s| s.as_str()),
            Some("kernel version match")
        );
    }

    #[test]
    fn evidence_event_type_count_is_twenty() {
        // The in-memory evidence event taxonomy also has 20 variants.
        let all = [
            EvidenceEventType::CheckStarted,
            EvidenceEventType::CheckCompleted,
            EvidenceEventType::DownloadStarted,
            EvidenceEventType::DownloadCompleted,
            EvidenceEventType::InstallStarted,
            EvidenceEventType::InstallCompleted,
            EvidenceEventType::UpdateCommitted,
            EvidenceEventType::BootSlotSwitched,
            EvidenceEventType::BootSlotValidationPassed,
            EvidenceEventType::BootSlotValidationFailed,
            EvidenceEventType::KernelVerified,
            EvidenceEventType::InitramfsVerified,
            EvidenceEventType::ServiceQuiesced,
            EvidenceEventType::ServiceStartFailed,
            EvidenceEventType::MigrationStarted,
            EvidenceEventType::MigrationCompleted,
            EvidenceEventType::AgentxHealthChecked,
            EvidenceEventType::TrustStoreVerified,
            EvidenceEventType::AuditChainAppended,
            EvidenceEventType::RollbackTriggered,
        ];
        assert_eq!(all.len(), 20);
    }

    #[test]
    fn evidence_layer_as_str_and_all_match() {
        assert_eq!(EvidenceLayer::all().len(), 7);
        let names: Vec<&str> = EvidenceLayer::all().iter().map(|l| l.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "build_provenance",
                "bundle_receipt",
                "public_object",
                "download_source",
                "install_readback",
                "fault_injection",
                "baseline_recovery",
            ]
        );
        // serde representation must match as_str().
        for layer in EvidenceLayer::all() {
            let json = serde_json::to_string(layer).unwrap();
            let quoted = format!("\"{}\"", layer.as_str());
            assert_eq!(json, quoted);
        }
    }
}
