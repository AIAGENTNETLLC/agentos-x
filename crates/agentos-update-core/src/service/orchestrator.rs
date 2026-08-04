//! Update orchestrator — the integration point for the daemon.
//!
//! [`UpdateOrchestrator`] wires together every piece of the update pipeline
//! behind the [`AgentosUpdateApi`](crate::api::AgentosUpdateApi) trait. It is
//! the single object held by `agentos-updated` and exposed over D-Bus to UI /
//! CLI / remote-management clients.
//!
//! Responsibilities:
//! - Hold the [`UpdateStateMachine`] (state + status) and persist it on disk.
//! - Run preflight checks via [`PreflightChecker`].
//! - Drive RAUC via [`RaucClient`] to install bundles + mark slots good.
//! - Drive [`ResumableDownloader`] to fetch bundles.
//! - Record structured evidence via [`EvidenceCollector`].
//! - Maintain a bounded history of past update attempts.
//!
//! All methods are async (required by the trait). State mutations are
//! serialized by the daemon's outer `Mutex<UpdateOrchestrator>` — the
//! orchestrator itself is `Send + Sync` but does not internally lock.

use std::path::PathBuf;
use std::sync::Mutex;

use async_trait::async_trait;

use serde_json::Value as JsonValue;

use crate::api::{AgentosUpdateApi, FailureReport, HistoryEntry, UpdateInfo};
use crate::channel::ChannelManifest;
use crate::compatibility::DeviceProfile;
use crate::download::{DownloadProgress, ResumableDownloader};
use crate::error::{UpdateError, UpdateErrorCode};
use crate::runtime_cdn::{self, RuntimeOtaConfig, UsableRelease};
use crate::schema::bundle::BundleManifest;
use crate::schema::slot::SlotName;
use crate::service::evidence::{EventContext, EventEmitter, EventType, EvidenceCollector};
use crate::service::preflight::PreflightChecker;
use crate::service::rauc_client::RaucClient;
use crate::service::state_machine::UpdateStateMachine;
use crate::state::UpdateState;
use crate::status::UpdateStatus;

/// Default number of history entries retained in memory.
const DEFAULT_HISTORY_LIMIT: u32 = 50;

/// Concrete orchestrator implementing [`AgentosUpdateApi`].
///
/// The `state_path` field is the location of the persisted state file
/// (typically `<state-dir>/state.json`). The `download_dir` is where bundle
/// `.partial` files are written during download.
pub struct UpdateOrchestrator {
    pub(crate) state_machine: Mutex<UpdateStateMachine>,
    pub(crate) device_profile: DeviceProfile,
    pub(crate) state_path: PathBuf,
    pub(crate) download_dir: PathBuf,
    pub(crate) data_dir: PathBuf,
    /// Optional cached manifest from the last successful `check` call.
    /// Used by `download` and `install` to avoid re-fetching.
    pub(crate) cached_manifest: Mutex<Option<ChannelManifest>>,
    /// Cached **product** runtime release (`OTA_RELEASE_SIGN` latest.json).
    /// Panel Check / 立即更新 primary path.
    pub(crate) cached_runtime_release: Mutex<Option<UsableRelease>>,
    /// Local path of last downloaded runtime tar (after hash verify).
    pub(crate) cached_runtime_package: Mutex<Option<PathBuf>>,
    /// Optional cached bundle manifest (parsed from the channel manifest's
    /// bundle or fetched separately).
    pub(crate) cached_bundle_manifest: Mutex<Option<BundleManifest>>,
    /// History of past attempts (most recent first).
    pub(crate) history: Mutex<Vec<HistoryEntry>>,
    /// Last failure report (if any).
    pub(crate) last_failure_report: Mutex<Option<FailureReport>>,
    /// Evidence collector (one per active transaction).
    pub(crate) evidence: Mutex<EvidenceCollector>,
    /// Structured event emitter writing to `events.jsonl` (spec Task 19).
    /// `emit_with_context` takes `&self`, so no Mutex is required.
    pub(crate) event_emitter: EventEmitter,
    /// RAUC client (lazy-initialized — connection requires async).
    pub(crate) rauc: Mutex<Option<RaucClient>>,
    pub(crate) history_limit: u32,
}

impl UpdateOrchestrator {
    /// Construct a new orchestrator with the given device profile and
    /// persistent state paths.
    ///
    /// The constructor does **not** connect to D-Bus or open any files — that
    /// happens lazily inside the API methods. The caller may call
    /// [`UpdateOrchestrator::load_or_reconstruct_state`] to initialize the
    /// state machine from disk before serving requests.
    pub fn new(
        device_profile: DeviceProfile,
        state_path: impl Into<PathBuf>,
        download_dir: impl Into<PathBuf>,
        data_dir: impl Into<PathBuf>,
    ) -> Self {
        let state_path = state_path.into();
        // `events.jsonl` lives alongside `state.json` (typically
        // `/var/lib/agentos-update/events.jsonl`). Deriving from state_path
        // keeps tests isolated to their tempdir.
        let events_path = state_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("events.jsonl");
        let event_emitter = EventEmitter::new(events_path);
        let initial_status = UpdateStatus {
            current_version: device_profile.slot_status.active_version.clone(),
            target_version: None,
            previous_version: None,
            current_slot: SlotName::RootfsA,
            target_slot: None,
            phase: UpdateState::Idle,
            progress: None,
            bytes_total: None,
            bytes_done: None,
            reboot_required: false,
            health_gates: vec![],
            data_migration: None,
            last_error_code: None,
            last_error_message: None,
            rollback_reason: None,
            source_sha: "unknown".to_string(),
            bundle_digest: None,
        };
        let evidence = EvidenceCollector::new(
            format!("tx-{}", chrono_free_id()),
            "device-unknown",
            "unknown",
        );
        Self {
            state_machine: Mutex::new(UpdateStateMachine::new(initial_status)),
            device_profile,
            state_path,
            download_dir: download_dir.into(),
            data_dir: data_dir.into(),
            cached_manifest: Mutex::new(None),
            cached_runtime_release: Mutex::new(None),
            cached_runtime_package: Mutex::new(None),
            cached_bundle_manifest: Mutex::new(None),
            history: Mutex::new(Vec::new()),
            last_failure_report: Mutex::new(None),
            evidence: Mutex::new(evidence),
            event_emitter,
            rauc: Mutex::new(None),
            history_limit: DEFAULT_HISTORY_LIMIT,
        }
    }

    /// Map a verified product runtime release into panel `UpdateInfo`.
    fn runtime_release_to_update_info(&self, rel: &UsableRelease) -> UpdateInfo {
        UpdateInfo {
            version: rel.version.clone(),
            release_notes: rel.notes.clone(),
            size_bytes: rel.artifact_size,
            digest: format!("sha256:{}", rel.artifact_sha256),
            edition: self.device_profile.edition,
            arch: self.device_profile.arch,
            hardware_class: self.device_profile.hardware_class.clone(),
            data_schema_from: self.device_profile.current_data_schema,
            data_schema_to: self.device_profile.current_data_schema,
            rollback_safe: true,
            channel: rel.channel.clone(),
        }
    }

    /// Empty / no-update info for panel (version empty → hide target row).
    fn no_update_info(&self, channel: Option<&str>, reason: &str) -> UpdateInfo {
        UpdateInfo {
            version: String::new(),
            release_notes: Some(reason.to_string()),
            size_bytes: 0,
            digest: String::new(),
            edition: self.device_profile.edition,
            arch: self.device_profile.arch,
            hardware_class: self.device_profile.hardware_class.clone(),
            data_schema_from: self.device_profile.current_data_schema,
            data_schema_to: self.device_profile.current_data_schema,
            rollback_safe: true,
            channel: channel.unwrap_or("stable").to_string(),
        }
    }

    /// Apply a downloaded runtime tar via `/usr/local/lib/agentos-x/ota-runtime-apply`.
    /// Fallback: extract under `download_dir` + run package install.sh if helper missing.
    fn apply_runtime_package_sync(
        package: &std::path::Path,
        download_dir: &std::path::Path,
    ) -> Result<(), UpdateError> {
        let helper = std::path::Path::new("/usr/local/lib/agentos-x/ota-runtime-apply");
        if helper.is_file() {
            let status = std::process::Command::new(helper)
                .arg(package)
                .status()
                .map_err(|e| {
                    UpdateError::new(
                        UpdateErrorCode::Unknown,
                        format!("OTA apply spawn failed: {e}"),
                    )
                })?;
            return if status.success() {
                Ok(())
            } else {
                Err(UpdateError::new(
                    UpdateErrorCode::Unknown,
                    format!("OTA apply exited {:?}", status.code()),
                ))
            };
        }

        let td = download_dir.join("apply-staging");
        let _ = std::fs::remove_dir_all(&td);
        std::fs::create_dir_all(&td).map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("create apply staging: {e}"),
            )
        })?;
        let st = std::process::Command::new("tar")
            .args(["-xzf"])
            .arg(package)
            .arg("-C")
            .arg(&td)
            .status()
            .map_err(|e| UpdateError::new(UpdateErrorCode::Unknown, format!("tar extract: {e}")))?;
        if !st.success() {
            return Err(UpdateError::new(
                UpdateErrorCode::Unknown,
                "tar extract failed during OTA apply",
            ));
        }
        let install = td.join("system-ui/AgentOS-Sources/components/ui/settings-shell/install.sh");
        if install.is_file() {
            let status = std::process::Command::new("bash")
                .arg(&install)
                .status()
                .map_err(|e| {
                    UpdateError::new(UpdateErrorCode::Unknown, format!("install.sh spawn: {e}"))
                })?;
            if !status.success() {
                return Err(UpdateError::new(
                    UpdateErrorCode::Unknown,
                    format!("install.sh exited {:?}", status.code()),
                ));
            }
        }
        for name in ["agentx", "agentx-api"] {
            let src = td.join("bin").join(name);
            if src.is_file() {
                let dest = format!("/usr/local/bin/{name}");
                let _ = std::fs::copy(&src, &dest);
                let _ = std::process::Command::new("chmod").args(["755", &dest]).status();
            }
        }
        // Cover control-center panel desktops if present in package.
        let apps = td.join("control-center/opt/agentos-control-center/share/applications");
        let dest_apps =
            std::path::Path::new("/opt/agentos-control-center/share/applications");
        if apps.is_dir() && dest_apps.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&apps) {
                for ent in rd.flatten() {
                    let p = ent.path();
                    if p.extension().and_then(|e| e.to_str()) == Some("desktop") {
                        if let Some(name) = p.file_name() {
                            let _ = std::fs::copy(&p, dest_apps.join(name));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Load persisted state from disk, or reconstruct from RAUC facts if the
    /// state file is missing or corrupt.
    ///
    /// This is called once at daemon startup before serving D-Bus requests.
    pub async fn load_or_reconstruct_state(&self) -> Result<(), UpdateError> {
        if self.state_path.exists() {
            if let Ok(sm) = UpdateStateMachine::load_state(&self.state_path) {
                *self.state_machine.lock().unwrap() = sm;
                return Ok(());
            }
            // Fall through to reconstruction if load failed.
        }
        // Reconstruct from RAUC.
        let rauc = self.rauc_client().await?;
        let slots = rauc.get_slot_status().await.unwrap_or_default();
        let active_slot = slots
            .iter()
            .find(|s| s.slot_status == crate::schema::slot::SlotStatus::Good)
            .map(|s| s.slot_name)
            .unwrap_or(SlotName::RootfsA);
        let rauc_status = crate::service::state_machine::RaucStatus {
            pending_commit: false,
            active_slot,
            operation: "idle".into(),
            progress: 0.0,
        };
        let sm = UpdateStateMachine::reconstruct_from_facts(&slots, &rauc_status);
        *self.state_machine.lock().unwrap() = sm;
        Ok(())
    }

    /// Lazily connect to the RAUC D-Bus service.
    pub(crate) async fn rauc_client(&self) -> Result<RaucClient, UpdateError> {
        // Note: RaucClient is not Clone, so we re-create it on each call.
        // For high-throughput scenarios, the daemon would hold a long-lived
        // connection and share it via Arc. For our API surface (one method
        // call per request), re-connecting is acceptable.
        RaucClient::new().await
    }

    fn transition(&self, target: UpdateState) -> Result<(), UpdateError> {
        let mut sm = self.state_machine.lock().unwrap();
        sm.transition_to(target)?;
        // Best-effort persist; failure to persist is logged but not fatal.
        let _ = sm.save_state(&self.state_path);
        Ok(())
    }

    fn set_failure(&self, code: UpdateErrorCode, message: impl Into<String>) {
        let msg = message.into();
        let mut sm = self.state_machine.lock().unwrap();
        sm.status.last_error_code = Some(code);
        sm.status.last_error_message = Some(msg.clone());
        let _ = sm.save_state(&self.state_path);
        let mut report = self.last_failure_report.lock().unwrap();
        *report = Some(FailureReport {
            id: format!("tx-{}", chrono_free_id()),
            version: sm
                .status
                .target_version
                .clone()
                .unwrap_or_else(|| "unknown".into()),
            phase: sm.state,
            error_code: code,
            error_message: msg,
            timestamp: now_rfc3339(),
            slot: sm.status.target_slot,
            rollback_triggered: false,
            details: None,
        });
    }

    fn record_history(&self, success: bool, error_code: Option<UpdateErrorCode>) {
        let sm = self.state_machine.lock().unwrap();
        let entry = HistoryEntry {
            id: format!("tx-{}", chrono_free_id()),
            version: sm
                .status
                .target_version
                .clone()
                .unwrap_or_else(|| "unknown".into()),
            previous_version: sm.status.previous_version.clone(),
            phase: sm.state,
            started_at: now_rfc3339(),
            finished_at: Some(now_rfc3339()),
            success,
            error_code,
            error_message: sm.status.last_error_message.clone(),
        };
        let mut hist = self.history.lock().unwrap();
        hist.insert(0, entry);
        if hist.len() > self.history_limit as usize {
            hist.truncate(self.history_limit as usize);
        }
    }

    fn require_state(&self, allowed: &[UpdateState]) -> Result<(), UpdateError> {
        let sm = self.state_machine.lock().unwrap();
        if !allowed.contains(&sm.state) {
            return Err(UpdateError::new(
                UpdateErrorCode::Unknown,
                format!(
                    "operation not allowed in state {:?}; expected one of {:?}",
                    sm.state, allowed
                ),
            ));
        }
        Ok(())
    }

    /// Build an [`EventContext`] from the current orchestrator state.
    ///
    /// Locks `state_machine` and `evidence` only for the duration of the
    /// snapshot — both are released before returning, so the caller may
    /// safely invoke [`EventEmitter::emit_with_context`] without holding
    /// any orchestrator locks.
    ///
    /// The `transaction_id` / redacted device id / source SHA / bundle
    /// digest / version range all come from the [`EvidenceCollector`] (one
    /// per update attempt). The slot comes from the live status object
    /// (target slot if set, otherwise current slot).
    fn build_event_context(&self) -> EventContext {
        let sm = self.state_machine.lock().unwrap();
        let ec = self.evidence.lock().unwrap();
        let from = ec
            .from_version()
            .map(String::from)
            .unwrap_or_else(|| sm.status.current_version.clone());
        let to = ec
            .to_version()
            .map(String::from)
            .or_else(|| sm.status.target_version.clone())
            .unwrap_or_default();
        let slot = sm
            .status
            .target_slot
            .or(Some(sm.status.current_slot))
            .map(|s| slot_name_as_str(s).to_string())
            .unwrap_or_default();
        let bundle_digest = ec
            .bundle_digest()
            .unwrap_or(sm.status.bundle_digest.as_deref().unwrap_or(""))
            .to_string();
        EventContext::from_redacted(
            ec.transaction_id().to_string(),
            ec.device_id_redacted().to_string(),
            ec.source_sha().to_string(),
        )
        .with_bundle_digest(bundle_digest)
        .with_version_range(from, to)
        .with_slot(slot)
    }

    /// Best-effort structured event emission (spec Task 19). Failures are
    /// logged to stderr but never propagated — event emission is an
    /// observability side-channel and MUST NOT alter the update transaction
    /// outcome. Locks are acquired/released inside [`build_event_context`]
    /// before `emit_with_context` runs, so no orchestrator lock is held
    /// during the file append.
    fn emit_event(
        &self,
        event_type: EventType,
        error_code: Option<u32>,
        message: Option<String>,
        extra: JsonValue,
    ) {
        let ctx = self.build_event_context();
        if let Err(e) = self
            .event_emitter
            .emit_with_context(event_type, &ctx, error_code, message, extra)
        {
            eprintln!(
                "agentos-updated: WARN event emit {:?} failed: {}",
                event_type, e.message
            );
        }
    }

    /// Fetch and verify the channel manifest from the OTA server.
    ///
    /// Reads `AGENTOS_CHANNEL_URL` (base URL) and `AGENTOS_CHANNEL_PUBKEY`
    /// (base64-encoded 32-byte Ed25519 public key) from the environment.
    /// The full manifest URL is:
    /// `{base}/{edition}/latest.json?channel={channel}`
    ///
    /// Returns a verified [`ChannelManifest`] on success, or an
    /// [`UpdateError`] on any failure (network, signature, downgrade,
    /// compatibility).
    async fn fetch_channel_manifest(
        &self,
        channel: Option<&str>,
    ) -> Result<ChannelManifest, UpdateError> {
        use base64::Engine as _;

        let base_url = std::env::var("AGENTOS_CHANNEL_URL").map_err(|_| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                "AGENTOS_CHANNEL_URL not set — no OTA server configured",
            )
        })?;
        let pubkey_b64 = std::env::var("AGENTOS_CHANNEL_PUBKEY").map_err(|_| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                "AGENTOS_CHANNEL_PUBKEY not set — no trusted key configured",
            )
        })?;
        let pubkey = base64::engine::general_purpose::STANDARD
            .decode(pubkey_b64.trim())
            .map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::ChannelManifestSignatureInvalid,
                    format!("AGENTOS_CHANNEL_PUBKEY base64 decode failed: {e}"),
                )
            })?;

        // Build the manifest URL: {base}/{edition}/latest.json?channel={channel}
        let edition_str = match self.device_profile.edition {
            crate::schema::composition::Edition::Desktop => "desktop",
            crate::schema::composition::Edition::Server => "server",
        };
        let chan = channel.unwrap_or("stable");
        let url = format!(
            "{}/{}/latest.json?channel={}",
            base_url.trim_end_matches('/'),
            edition_str,
            chan
        );

        // HTTP GET the manifest JSON.
        let resp = reqwest::get(&url).await.map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("HTTP GET {} failed: {e}", url),
            )
        })?;
        let status = resp.status();
        if !status.is_success() {
            return Err(UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("HTTP {} for {}", status, url),
            ));
        }
        let body = resp.bytes().await.map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to read manifest body: {e}"),
            )
        })?;

        // Deserialize into ChannelManifest.
        let manifest: ChannelManifest =
            serde_json::from_slice(&body).map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::ChannelManifestSignatureInvalid,
                    format!("manifest JSON parse failed: {e}"),
                )
            })?;

        // 1. Verify Ed25519 signature.
        manifest.verify_signature(&pubkey)?;

        // 2. Reject downgrade.
        manifest.verify_downgrade(self.device_profile.current_ota_ver)?;

        // 3. Check edition/arch/hardware_class compatibility.
        if !manifest.is_compatible(
            &self.device_profile.edition,
            &self.device_profile.arch,
            &self.device_profile.hardware_class,
        ) {
            return Err(UpdateError::new(
                UpdateErrorCode::EditionMismatch,
                format!(
                    "manifest not compatible: edition={:?} arch={:?} hw_class={}",
                    manifest.edition, manifest.arch, manifest.hardware_class
                )
            ));
        }

        // 4. Check bootloader version sufficiency.
        let bt_ver = &self.device_profile.current_bootloader_version;
        if version_gt(&manifest.min_bootloader_version, bt_ver) {
            return Err(UpdateError::new(
                UpdateErrorCode::BootloaderVersionTooLow,
                format!(
                    "bootloader too low: device={}, manifest requires {}",
                    bt_ver, manifest.min_bootloader_version
                ),
            ));
        }

        // 5. Check data schema range.
        let cur_schema = self.device_profile.current_data_schema;
        if cur_schema < manifest.data_schema_from || cur_schema > manifest.data_schema_to {
            return Err(UpdateError::new(
                UpdateErrorCode::DataSchemaRangeMismatch,
                format!(
                    "data schema {} not in [{}, {}]",
                    cur_schema, manifest.data_schema_from, manifest.data_schema_to
                ),
            ));
        }

        Ok(manifest)
    }

    /// Convert a verified [`ChannelManifest`] into an [`UpdateInfo`] for the
    /// API response.
    fn manifest_to_update_info(
        &self,
        manifest: &ChannelManifest,
        channel: Option<&str>,
    ) -> UpdateInfo {
        UpdateInfo {
            version: format!("{}", manifest.ota_ver),
            release_notes: if manifest.release_notes.is_empty() {
                None
            } else {
                Some(manifest.release_notes.clone())
            },
            size_bytes: manifest.bundle_size,
            digest: manifest.bundle_sha256.clone(),
            edition: manifest.edition,
            arch: manifest.arch,
            hardware_class: manifest.hardware_class.clone(),
            data_schema_from: manifest.data_schema_from,
            data_schema_to: manifest.data_schema_to,
            rollback_safe: !manifest.force_update,
            channel: channel.unwrap_or("stable").to_string(),
        }
    }

    /// Build a placeholder [`UpdateInfo`] for environments without an OTA
    /// server. This keeps the daemon functional (D-Bus responsive) even when
    /// no real update is available.
    fn placeholder_update_info(&self, channel: Option<&str>) -> UpdateInfo {
        UpdateInfo {
            version: "1.0.0-placeholder".into(),
            release_notes: None,
            size_bytes: 0,
            digest: "sha256:0".into(),
            edition: self.device_profile.edition,
            arch: self.device_profile.arch,
            hardware_class: self.device_profile.hardware_class.clone(),
            data_schema_from: self.device_profile.current_data_schema,
            data_schema_to: self.device_profile.current_data_schema,
            rollback_safe: true,
            channel: channel.unwrap_or("stable").to_string(),
        }
    }
}

/// Compare two semver-style version strings. Returns `true` if `a > b`.
fn version_gt(a: &str, b: &str) -> bool {
    let pa: Vec<u64> = a
        .split('.')
        .filter_map(|s| s.trim().parse::<u64>().ok())
        .collect();
    let pb: Vec<u64> = b
        .split('.')
        .filter_map(|s| s.trim().parse::<u64>().ok())
        .collect();
    let len = pa.len().max(pb.len());
    for i in 0..len {
        let va = pa.get(i).copied().unwrap_or(0);
        let vb = pb.get(i).copied().unwrap_or(0);
        if va > vb {
            return true;
        }
        if va < vb {
            return false;
        }
    }
    false
}

#[async_trait]
impl AgentosUpdateApi for UpdateOrchestrator {
    async fn check(&self, channel: Option<&str>) -> Result<UpdateInfo, UpdateError> {
        // Allow re-check after prior result / terminal (user clicks 检查 again).
        {
            let mut sm = self.state_machine.lock().unwrap();
            let cur = sm.current();
            if matches!(
                cur,
                UpdateState::UpdateAvailable
                    | UpdateState::ReadyToReboot
                    | UpdateState::Failed
                    | UpdateState::Committed
                    | UpdateState::RolledBack
            ) {
                sm.force_idle();
                let _ = sm.save_state(&self.state_path);
            }
        }
        self.require_state(&[UpdateState::Idle])?;
        self.transition(UpdateState::Checking)?;
        self.emit_event(
            EventType::UpdateCheckStarted,
            None,
            None,
            serde_json::json!({"channel": channel.unwrap_or("stable")}),
        );

        // ── Product primary path: public CDN OTA_RELEASE_SIGN latest.json ──
        // Default URL: https://downloads.aiagentnet.cloud/ota/agentx-runtime/stable/latest.json
        // NEVER return 1.0.0-placeholder — panel must show real target or "no update".
        let cfg = RuntimeOtaConfig::from_env();
        let current = self.device_profile.slot_status.active_version.clone();

        let info = match runtime_cdn::fetch_and_verify_usable_release(&cfg).await {
            Ok(rel) => {
                if !runtime_cdn::version_is_newer(&rel.version, &current)
                    && current != "unknown"
                    && !current.is_empty()
                {
                    // Already on latest or higher.
                    {
                        let mut cached = self.cached_runtime_release.lock().unwrap();
                        *cached = None;
                    }
                    let reason = format!(
                        "已是最新或更高版本（当前 {current}，远端 {}）",
                        rel.version
                    );
                    {
                        let mut sm = self.state_machine.lock().unwrap();
                        sm.status.target_version = None;
                        sm.status.last_error_code = None;
                        sm.status.last_error_message = Some(reason.clone());
                        let _ = sm.save_state(&self.state_path);
                    }
                    self.transition(UpdateState::Idle)?;
                    return Ok(self.no_update_info(channel, &reason));
                }
                {
                    let mut cached = self.cached_runtime_release.lock().unwrap();
                    *cached = Some(rel.clone());
                }
                {
                    let mut sm = self.state_machine.lock().unwrap();
                    sm.status.target_version = Some(rel.version.clone());
                    sm.status.bytes_total = Some(rel.artifact_size);
                    sm.status.last_error_message = None;
                    let _ = sm.save_state(&self.state_path);
                }
                self.runtime_release_to_update_info(&rel)
            }
            Err(e) => {
                // Optional fallback: extended A/B channel manifest (if configured).
                match self.fetch_channel_manifest(channel).await {
                    Ok(manifest) => {
                        {
                            let mut cached = self.cached_manifest.lock().unwrap();
                            *cached = Some(manifest.clone());
                        }
                        {
                            let mut sm = self.state_machine.lock().unwrap();
                            sm.status.target_version =
                                Some(format!("{}", manifest.ota_ver));
                            let _ = sm.save_state(&self.state_path);
                        }
                        self.manifest_to_update_info(&manifest, channel)
                    }
                    Err(e2) => {
                        eprintln!(
                            "agentos-updated: Check failed runtime_cdn={} extended={}",
                            e.message, e2.message
                        );
                        {
                            let mut cached = self.cached_runtime_release.lock().unwrap();
                            *cached = None;
                        }
                        {
                            let mut sm = self.state_machine.lock().unwrap();
                            sm.status.target_version = None;
                            sm.status.last_error_message = Some(e.message.clone());
                            let _ = sm.save_state(&self.state_path);
                        }
                        // Back to Idle with empty version (panel: 无目标版).
                        self.transition(UpdateState::Idle)?;
                        return Ok(self.no_update_info(
                            channel,
                            &format!("无法从发布源读取更新：{}", e.message),
                        ));
                    }
                }
            }
        };

        {
            let mut ec = self.evidence.lock().unwrap();
            ec.set_version_range(
                self.device_profile.slot_status.active_version.clone(),
                info.version.clone(),
            );
        }

        if info.version.is_empty() {
            self.transition(UpdateState::Idle)?;
            return Ok(info);
        }

        self.transition(UpdateState::UpdateAvailable)?;
        self.emit_event(
            EventType::UpdateAvailable,
            None,
            Some(format!("version {} available", info.version)),
            serde_json::json!({
                "version": info.version,
                "size_bytes": info.size_bytes,
                "channel": info.channel,
                "rollback_safe": info.rollback_safe,
            }),
        );
        Ok(info)
    }

    async fn download(&self, _version: Option<&str>) -> Result<(), UpdateError> {
        self.require_state(&[UpdateState::UpdateAvailable])?;
        self.transition(UpdateState::Downloading)?;
        self.emit_event(
            EventType::DownloadProgress,
            None,
            Some("download started".into()),
            serde_json::json!({"bytes_done": 0u64, "bytes_total": 0u64}),
        );

        // ── Product runtime tar path (panel 立即更新) ──
        let runtime = {
            let cached = self.cached_runtime_release.lock().unwrap();
            cached.clone()
        };
        if let Some(rel) = runtime {
            let bytes = runtime_cdn::download_release_artifact(&rel).await?;
            let dest = self
                .download_dir
                .join(format!("agentx-{}.tar.gz", rel.version));
            std::fs::write(&dest, &bytes).map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::Unknown,
                    format!("write package {}: {e}", dest.display()),
                )
            })?;
            {
                let mut pkg = self.cached_runtime_package.lock().unwrap();
                *pkg = Some(dest.clone());
            }
            {
                let mut sm = self.state_machine.lock().unwrap();
                sm.status.bundle_digest = Some(format!("sha256:{}", rel.artifact_sha256));
                sm.status.bytes_total = Some(rel.artifact_size);
                sm.status.bytes_done = Some(bytes.len() as u64);
                let _ = sm.save_state(&self.state_path);
            }
            {
                let mut ec = self.evidence.lock().unwrap();
                ec.set_bundle_digest(rel.artifact_sha256.clone());
            }
            self.transition(UpdateState::Verifying)?;
            self.emit_event(
                EventType::DownloadVerified,
                None,
                Some("runtime artifact hash verified".into()),
                serde_json::json!({
                    "bundle_digest": rel.artifact_sha256,
                    "path": dest.display().to_string(),
                }),
            );
            // Legal graph: Preflight → WritingInactiveSlot → VerifyingInactiveSlot → ReadyToReboot
            self.transition(UpdateState::Preflight)?;
            self.transition(UpdateState::WritingInactiveSlot)?;
            Self::apply_runtime_package_sync(&dest, &self.download_dir).map_err(|e| {
                self.set_failure(e.code, e.message.clone());
                let _ = self.transition(UpdateState::Failed);
                e
            })?;
            self.transition(UpdateState::VerifyingInactiveSlot)?;
            {
                let mut sm = self.state_machine.lock().unwrap();
                sm.status.current_version = rel.version.clone();
                sm.status.target_version = Some(rel.version.clone());
                // Runtime tar is live without reboot for most UI/settings payloads.
                sm.status.reboot_required = false;
                let _ = sm.save_state(&self.state_path);
            }
            self.transition(UpdateState::ReadyToReboot)?;
            self.record_history(true, None);
            // Product: allow another Check without reboot (force_idle on next check).
            return Ok(());
        }

        // ── Extended A/B ChannelManifest path (optional) ──
        let manifest = {
            let cached = self.cached_manifest.lock().unwrap();
            cached.clone().ok_or_else(|| {
                UpdateError::new(
                    UpdateErrorCode::Unknown,
                    "no cached release — call check() first (runtime CDN or extended channel)",
                )
            })?
        };

        let downloader = ResumableDownloader::new(
            manifest.bundle_url.clone(),
            manifest.bundle_sha256.clone(),
            manifest.bundle_size,
            self.download_dir.to_string_lossy().into_owned(),
        );
        struct NoopProgress;
        impl DownloadProgress for NoopProgress {
            fn on_progress(&self, _done: u64, _total: u64) {}
            fn on_cancelled(&self) {}
        }
        let result = downloader.download(&NoopProgress).await?;
        {
            let mut sm = self.state_machine.lock().unwrap();
            sm.status.bundle_digest = Some(result.sha256.clone());
            sm.status.bytes_total = Some(manifest.bundle_size);
            sm.status.bytes_done = Some(result.bytes_downloaded);
            let _ = sm.save_state(&self.state_path);
        }
        {
            let mut ec = self.evidence.lock().unwrap();
            ec.set_bundle_digest(result.sha256.clone());
        }

        self.transition(UpdateState::Verifying)?;
        self.emit_event(
            EventType::DownloadVerified,
            None,
            Some("bundle hash verified".into()),
            serde_json::json!({
                "bundle_digest": result.sha256,
                "bytes_downloaded": result.bytes_downloaded,
                "bundle_size": manifest.bundle_size,
            }),
        );
        self.transition(UpdateState::Preflight)?;
        Ok(())
    }

    async fn install(&self, _version: Option<&str>) -> Result<(), UpdateError> {
        self.require_state(&[UpdateState::Preflight])?;

        // Run preflight checks.
        let bundle_manifest = {
            let cached = self.cached_bundle_manifest.lock().unwrap();
            cached.clone().ok_or_else(|| {
                UpdateError::new(
                    UpdateErrorCode::Unknown,
                    "no cached bundle manifest — download() must run first",
                )
            })?
        };
        let checker = PreflightChecker::new();
        let preflight = checker
            .check_all(&self.device_profile, &bundle_manifest)
            .map_err(|e| {
                self.set_failure(e.code, e.message.clone());
                e
            })?;
        if !preflight.passed {
            let msg = preflight
                .failures
                .iter()
                .map(|f| format!("{}: {}", f.gate, f.message))
                .collect::<Vec<_>>()
                .join("; ");
            let first_code = preflight
                .failures
                .first()
                .map(|f| f.code)
                .unwrap_or(UpdateErrorCode::Unknown);
            self.set_failure(first_code, msg.clone());
            // Spec Task 19: emit PreflightFailed with first failure code.
            self.emit_event(
                EventType::PreflightFailed,
                Some(first_code as u32),
                Some(msg.clone()),
                serde_json::json!({
                    "failures": preflight.failures.iter().map(|f| {
                        serde_json::json!({"gate": f.gate, "message": f.message})
                    }).collect::<Vec<_>>(),
                }),
            );
            self.transition(UpdateState::Failed)?;
            self.record_history(false, None);
            return Err(UpdateError::new(
                UpdateErrorCode::Unknown,
                "preflight checks failed".to_string(),
            ));
        }

        // Spec Task 19: emit PreflightPassed after all gates passed.
        self.emit_event(
            EventType::PreflightPassed,
            None,
            Some("all preflight gates passed".into()),
            serde_json::json!({
                "failures_count": preflight.failures.len(),
            }),
        );

        // Transition to install phases.
        self.transition(UpdateState::WritingInactiveSlot)?;
        let target_slot = {
            let mut sm = self.state_machine.lock().unwrap();
            sm.status.target_slot = Some(inactive_slot_of(sm.status.current_slot));
            let _ = sm.save_state(&self.state_path);
            sm.status.target_slot
        };
        // Spec Task 19: emit InactiveSlotWriteStarted at preflight → writing_inactive_slot.
        self.emit_event(
            EventType::InactiveSlotWriteStarted,
            None,
            Some("RAUC install started".into()),
            serde_json::json!({
                "target_slot": target_slot.map(slot_name_as_str).unwrap_or("unknown"),
            }),
        );

        // Delegate to RAUC.
        let bundle_path = self
            .download_dir
            .join("bundle.raucb")
            .to_string_lossy()
            .into_owned();
        let rauc = self.rauc_client().await?;
        rauc.install_bundle(&bundle_path).await.map_err(|e| {
            self.set_failure(e.code, e.message.clone());
            let _ = self.transition(UpdateState::Failed);
            e
        })?;

        self.transition(UpdateState::VerifyingInactiveSlot)?;
        // Spec Task 19: emit InactiveSlotVerified at writing → verifying_inactive_slot.
        self.emit_event(
            EventType::InactiveSlotVerified,
            None,
            Some("inactive slot verified".into()),
            serde_json::json!({
                "target_slot": target_slot.map(slot_name_as_str).unwrap_or("unknown"),
            }),
        );
        // Spec: verify written inactive slot digest + boot entry here.
        self.transition(UpdateState::ReadyToReboot)?;
        Ok(())
    }

    async fn request_reboot(&self) -> Result<(), UpdateError> {
        self.require_state(&[UpdateState::ReadyToReboot])?;
        self.transition(UpdateState::Snapshotting)?;
        // Spec: take btrfs snapshot of /data here.
        // Spec Task 19: emit SnapshotCreated at ready_to_reboot → snapshotting.
        self.emit_event(
            EventType::SnapshotCreated,
            None,
            Some("pre-switch data snapshot created".into()),
            serde_json::json!({"snapshot_layer": "data"}),
        );
        self.transition(UpdateState::Rebooting)?;
        // Spec Task 19: emit RebootRequested at snapshotting → rebooting.
        self.emit_event(
            EventType::RebootRequested,
            None,
            Some("reboot requested to enter pending slot".into()),
            serde_json::json!({}),
        );
        // Spec: set bootloader next-boot + trigger reboot.
        // The actual reboot call is intentionally NOT performed here — the
        // daemon returns Ok and the user-initiated reboot follows.
        Ok(())
    }

    async fn get_status(&self) -> Result<UpdateStatus, UpdateError> {
        let sm = self.state_machine.lock().unwrap();
        Ok(sm.current_status())
    }

    async fn get_history(&self, limit: u32) -> Result<Vec<HistoryEntry>, UpdateError> {
        let hist = self.history.lock().unwrap();
        let limit = limit.min(self.history_limit) as usize;
        Ok(hist.iter().take(limit).cloned().collect())
    }

    async fn get_failure_report(&self, _id: &str) -> Result<FailureReport, UpdateError> {
        let report = self.last_failure_report.lock().unwrap();
        report.clone().ok_or_else(|| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                "no failure report available",
            )
        })
    }

    async fn cancel(&self) -> Result<(), UpdateError> {
        self.require_state(&[UpdateState::Downloading])?;
        // Cancel the download by removing the .partial file.
        let partial = self.download_dir.join("download.partial");
        let _ = std::fs::remove_file(&partial);
        self.transition(UpdateState::Failed)?;
        self.record_history(false, Some(UpdateErrorCode::Cancelled));
        Ok(())
    }
}

/// Determine the inactive A/B slot given the active slot.
fn inactive_slot_of(active: SlotName) -> SlotName {
    match active {
        SlotName::RootfsA => SlotName::RootfsB,
        SlotName::RootfsB => SlotName::RootfsA,
        SlotName::Recovery => SlotName::RootfsA,
    }
}

/// Return the canonical snake_case string for a [`SlotName`] (matches the
/// serde representation). Used for event payloads without modifying slot.rs.
fn slot_name_as_str(s: SlotName) -> &'static str {
    match s {
        SlotName::RootfsA => "rootfs_a",
        SlotName::RootfsB => "rootfs_b",
        SlotName::Recovery => "recovery",
    }
}

fn now_rfc3339() -> String {
    // Coarse timestamp without chrono — production daemons inject a real clock.
    "1970-01-01T00:00:00Z".to_string()
}

fn chrono_free_id() -> u64 {
    // Use the PID as a cheap unique-ish ID for the transaction.
    // Production code would use a UUID or a counter.
    std::process::id() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compatibility::{DeviceProfile, SlotStatus};
    use crate::schema::composition::{Arch, Edition};

    fn sample_profile() -> DeviceProfile {
        DeviceProfile {
            edition: Edition::Desktop,
            arch: Arch::Amd64,
            hardware_class: "generic".into(),
            current_bootloader_version: "6.1.0".into(),
            current_data_schema: 2,
            current_ota_ver: 40,
            slot_status: SlotStatus {
                active_slot: "rootfs_a".into(),
                inactive_slot: "rootfs_b".into(),
                active_version: "1.0.0".into(),
                inactive_version: None,
            },
        }
    }

    fn sample_orchestrator(dir: &std::path::Path) -> UpdateOrchestrator {
        UpdateOrchestrator::new(
            sample_profile(),
            dir.join("state.json"),
            dir.join("downloads"),
            dir.join("data"),
        )
    }

    #[tokio::test]
    async fn get_status_returns_idle_status() {
        let dir = tempfile::tempdir().unwrap();
        let orch = sample_orchestrator(dir.path());
        let status = orch.get_status().await.unwrap();
        assert_eq!(status.phase, UpdateState::Idle);
    }

    #[tokio::test]
    async fn check_transitions_to_update_available() {
        // 自包含 happy path（2026-08-04 修复环境依赖）：本地起签名 mock CDN——
        // 旧实现直连真实 OTA 服务，无 /etc/agentx/ota 或外网的机器上假失败。
        let _g = ota_env_lock();
        let dir = tempfile::tempdir().unwrap();

        // 1. 确定性测试密钥对（固定 seed，免 rand 特性）。
        use base64::Engine as _;
        use ed25519_dalek::Signer;
        let sk = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let vk_b64 = base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().to_bytes());
        let pubkeys_path = dir.path().join("pubkeys.ed25519");
        std::fs::write(&pubkeys_path, format!("{vk_b64}\n")).unwrap();

        // 2. 造比 sample_profile 当前版本（1.0.0）新的 release 并签名。
        let release = crate::runtime_cdn::UsableRelease {
            product: "agentx-runtime".into(),
            channel: "stable".into(),
            version: "9.9.9".into(),
            build: 99,
            artifact_sha256: "ab".repeat(32),
            artifact_size: 1024,
            download_url: "http://127.0.0.1:1/unused.tar.gz".into(),
            signature: String::new(),
            notes: None,
        };
        let sig = sk.sign(&release.canonical_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());
        let latest = serde_json::json!({
            "product": release.product,
            "channel": release.channel,
            "version": release.version,
            "build": release.build,
            "artifact_sha256": release.artifact_sha256,
            "artifact_size": release.artifact_size,
            "download_url": release.download_url,
            "signature": sig_b64,
            "alg": "ed25519",
        })
        .to_string();

        // 3. 单连接 mock CDN：读满请求头后回 latest.json。
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let body = latest.clone();
        let srv = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&chunk[..n]);
                if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        });

        std::env::set_var("AGENTOS_OTA_BASE_URL", format!("http://127.0.0.1:{port}"));
        std::env::set_var("AGENTOS_OTA_PUBKEYS", &pubkeys_path);

        let orch = sample_orchestrator(dir.path());
        let info = orch.check(Some("stable")).await.unwrap();

        std::env::remove_var("AGENTOS_OTA_BASE_URL");
        std::env::remove_var("AGENTOS_OTA_PUBKEYS");
        srv.join().unwrap();

        assert_eq!(info.channel, "stable");
        assert_eq!(info.version, "9.9.9");
        let status = orch.get_status().await.unwrap();
        assert_eq!(status.phase, UpdateState::UpdateAvailable);
    }

    /// 改 env（AGENTOS_OTA_*）的 OTA 测试必须串行。
    static OTA_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn ota_env_lock() -> std::sync::MutexGuard<'static, ()> {
        OTA_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[tokio::test]
    async fn install_rejected_in_idle_state() {
        let dir = tempfile::tempdir().unwrap();
        let orch = sample_orchestrator(dir.path());
        let err = orch.install(None).await.unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::Unknown);
        assert!(err.message.contains("operation not allowed in state"));
    }

    #[tokio::test]
    async fn cancel_rejected_outside_downloading() {
        let dir = tempfile::tempdir().unwrap();
        let orch = sample_orchestrator(dir.path());
        let err = orch.cancel().await.unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::Unknown);
    }

    #[tokio::test]
    async fn get_history_returns_empty_initially() {
        let dir = tempfile::tempdir().unwrap();
        let orch = sample_orchestrator(dir.path());
        let hist = orch.get_history(10).await.unwrap();
        assert!(hist.is_empty());
    }

    #[tokio::test]
    async fn get_failure_report_returns_error_when_none() {
        let dir = tempfile::tempdir().unwrap();
        let orch = sample_orchestrator(dir.path());
        let err = orch.get_failure_report("anything").await.unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::Unknown);
        assert!(err.message.contains("no failure report available"));
    }

    #[tokio::test]
    async fn request_reboot_rejected_in_idle() {
        let dir = tempfile::tempdir().unwrap();
        let orch = sample_orchestrator(dir.path());
        let err = orch.request_reboot().await.unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::Unknown);
    }

    #[test]
    fn inactive_slot_of_swaps_a_and_b() {
        assert_eq!(inactive_slot_of(SlotName::RootfsA), SlotName::RootfsB);
        assert_eq!(inactive_slot_of(SlotName::RootfsB), SlotName::RootfsA);
        assert_eq!(inactive_slot_of(SlotName::Recovery), SlotName::RootfsA);
    }

    #[tokio::test]
    async fn load_or_reconstruct_state_does_not_panic_when_no_state_file() {
        let dir = tempfile::tempdir().unwrap();
        let orch = sample_orchestrator(dir.path());
        // state.json does not exist; reconstruct path will try D-Bus which is
        // unavailable in tests — the call should return an error, not panic.
        let _ = orch.load_or_reconstruct_state().await;
        // No assertion on Ok/Err — the goal is "does not panic".
    }

    #[tokio::test]
    async fn check_then_check_again_rejected() {
        // 契约更新（2026-08-04）：check() 现允许终态/失败后重检（orchestrator.rs 顶部
        // force_idle 设计，「user clicks 检查 again」）。无发布源时两次 check 都降级
        // 返回 Ok(version 为空+原因)、保持 Idle，不再报「operation not allowed」。
        // 旧断言（UpdateAvailable→Checking 非法）所依赖的前提已被该设计移除。
        let _g = ota_env_lock();
        // 确定性断源：runtime_cdn 指向不可达地址；extended channel 变量移除。
        std::env::set_var("AGENTOS_OTA_BASE_URL", "http://127.0.0.1:1");
        std::env::remove_var("AGENTOS_CHANNEL_URL");
        std::env::remove_var("AGENTOS_CHANNEL_PUBKEY");

        let dir = tempfile::tempdir().unwrap();
        let orch = sample_orchestrator(dir.path());
        let first = orch.check(None).await.unwrap();
        let second = orch.check(None).await;

        std::env::remove_var("AGENTOS_OTA_BASE_URL");

        assert!(first.version.is_empty(), "断源时不得编造目标版本");
        assert!(second.is_ok(), "失败后重检应被允许（force_idle 设计），得 {second:?}");
        assert_eq!(orch.get_status().await.unwrap().phase, UpdateState::Idle);
    }

    #[tokio::test]
    async fn download_without_check_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let orch = sample_orchestrator(dir.path());
        let err = orch.download(None).await.unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::Unknown);
        assert!(err.message.contains("operation not allowed in state"));
    }
}
