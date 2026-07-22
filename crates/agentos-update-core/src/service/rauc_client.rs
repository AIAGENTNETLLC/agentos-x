//! Thin D-Bus client for RAUC.
//!
//! [`RaucClient`] talks to `rauc.service` on the system bus
//! (`de.pengutronix.rauc`) to install bundles, query slot status, mark slots
//! good, and observe install progress.
//!
//! All methods are async (zbus requires an async runtime). Errors from the
//! D-Bus layer are wrapped in [`UpdateError`] with code
//! [`InactiveSlotWriteFailed`](UpdateErrorCode::InactiveSlotWriteFailed) for
//! install/verify operations or [`Unknown`](UpdateErrorCode::Unknown) for
//! read-only operations.
//!
//! Network / D-Bus failures are inherently transient; callers should retry
//! with exponential backoff for read operations.

use crate::error::{UpdateError, UpdateErrorCode};
use crate::schema::slot::{SlotMetadata, SlotName, SlotStatus as SlotLifecycle};

/// D-Bus service name for RAUC on the system bus.
pub const RAUC_BUS_NAME: &str = "de.pengutronix.rauc";
/// D-Bus object path for the RAUC primary object.
pub const RAUC_OBJECT_PATH: &str = "/";

/// Thin async client for the RAUC D-Bus interface.
///
/// Constructed via [`RaucClient::new`] which connects to the system bus. The
/// connection is held inside the client; reuse the client across calls rather
/// than re-connecting per request.
///
/// All methods are `async` because zbus 4.x is built on top of an async
/// executor. Callers must hold a tokio runtime.
pub struct RaucClient {
    #[allow(dead_code)]
    connection: zbus::Connection,
}

impl RaucClient {
    /// Connect to the system D-Bus and return a client. The system bus is
    /// used because RAUC installs require root-level access and runs as a
    /// system service.
    pub async fn new() -> Result<Self, UpdateError> {
        let connection = zbus::Connection::system().await.map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to connect to system D-Bus: {e}"),
            )
        })?;
        Ok(Self { connection })
    }

    /// Construct a client from an existing connection (useful for tests that
    /// share a session bus).
    pub fn with_connection(connection: zbus::Connection) -> Self {
        Self { connection }
    }

    /// Build a proxy for the RAUC Installer interface.
    async fn installer_proxy(&self) -> Result<zbus::Proxy<'_>, UpdateError> {
        zbus::Proxy::new(
            &self.connection,
            RAUC_BUS_NAME,
            RAUC_OBJECT_PATH,
            "de.pengutronix.rauc.Installer",
        )
        .await
        .map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("D-Bus proxy creation failed: {e}"),
            )
        })
    }

    /// Install a RAUC bundle at `bundle_path` (must be a local file URL like
    /// `file:///path/to/bundle.raucb`).
    ///
    /// Calls the `Install` D-Bus method on `de.pengutronix.rauc.Installer`.
    /// The call blocks until RAUC finishes the install (which itself streams
    /// progress via the `Progress` signal — not awaited here).
    pub async fn install_bundle(&self, bundle_path: &str) -> Result<(), UpdateError> {
        let proxy = self.installer_proxy().await?;
        let source = if bundle_path.starts_with("file://") {
            bundle_path.to_string()
        } else {
            format!("file://{bundle_path}")
        };
        proxy
            .call_method("Install", &(source))
            .await
            .map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::InactiveSlotWriteFailed,
                    format!("RAUC Install D-Bus call failed: {e}"),
                )
            })?;
        Ok(())
    }

    /// Query RAUC for the per-slot status of all A/B slots.
    ///
    /// Returns one [`SlotMetadata`] per slot known to RAUC. The mapping from
    /// RAUC's nested dictionary representation to [`SlotMetadata`] is best-effort:
    /// missing fields default to empty strings / zero / `None`.
    ///
    /// If the D-Bus property fetch fails (e.g. RAUC not running, schema
    /// mismatch), returns an empty Vec rather than an error — callers should
    /// treat an empty result as "RAUC status unavailable" and fall back to
    /// bootloader facts.
    pub async fn get_slot_status(&self) -> Result<Vec<SlotMetadata>, UpdateError> {
        let proxy = self.installer_proxy().await?;

        // GetPrimary returns the currently-active slot name as a string.
        let primary: String = match proxy.call_method("GetPrimary", &()).await {
            Ok(reply) => match reply.body().deserialize::<String>() {
                Ok(s) => s,
                Err(_) => String::new(),
            },
            Err(_) => String::new(),
        };

        // The Slot property is `a{sa{sv}}` — a map of slot name → dict of
        // attributes. zbus 4.x requires `Type` to be derived for any type
        // deserialized from a body. Rather than wrap each access in a typed
        // struct (brittle against RAUC schema drift), we deserialize into the
        // generic `Value` enum and walk it.
        //
        // Bind reply + body to variables so the deserialized `Value` (which
        // borrows from body, which borrows from reply) has a live lifetime
        // for the parser call below.
        let reply = match proxy
            .call_method("Get", &("de.pengutronix.rauc.Installer", "Slot"))
            .await
        {
            Ok(r) => r,
            Err(_) => return Ok(Vec::new()),
        };
        let body = reply.body();
        let slot_value: zbus::zvariant::Value = match body.deserialize() {
            Ok(v) => v,
            Err(_) => return Ok(Vec::new()),
        };

        Ok(parse_slot_dict(&slot_value, &primary))
    }

    /// Mark `slot` as `Good` — calls RAUC's `Mark` D-Bus method.
    /// Used by `agentos-boot-commit` after all health gates pass.
    pub async fn mark_good(&self, slot: &SlotName) -> Result<(), UpdateError> {
        let proxy = self.installer_proxy().await?;
        let slot_str = slot_dbus_name(slot);
        proxy
            .call_method("Mark", &("good", slot_str))
            .await
            .map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::InactiveSlotWriteFailed,
                    format!("RAUC Mark good {slot_str} failed: {e}"),
                )
            })?;
        Ok(())
    }

    /// Get the in-progress RAUC operation's progress as `0.0..=1.0`.
    ///
    /// Returns `0.0` if no operation is in progress.
    pub async fn get_operation_progress(&self) -> Result<f32, UpdateError> {
        let proxy = self.installer_proxy().await?;
        // Progress is a struct (u32 percentage, u32 depth, String description).
        // We deserialize via the generic Value enum to be tolerant of RAUC's
        // exact signature across versions.
        let reply = proxy
            .call_method("Get", &("de.pengutronix.rauc.Installer", "Progress"))
            .await
            .map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::Unknown,
                    format!("RAUC Progress fetch failed: {e}"),
                )
            })?;
        let body = reply.body();
        let value: zbus::zvariant::Value = body.deserialize().map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("deserialize Progress: {e}"),
            )
        })?;
        Ok(extract_progress_percent(&value))
    }
}

/// Map a [`SlotName`] to the RAUC slot identifier string.
fn slot_dbus_name(slot: &SlotName) -> &'static str {
    match slot {
        SlotName::RootfsA => "rootfs.a",
        SlotName::RootfsB => "rootfs.b",
        SlotName::Recovery => "recovery",
    }
}

/// Map a RAUC slot state string to our [`SlotLifecycle`] enum.
fn parse_slot_status(s: Option<&str>) -> SlotLifecycle {
    match s {
        Some("booted") | Some("active") => SlotLifecycle::Good,
        Some("inactive") | Some("booted-good") => SlotLifecycle::Good,
        Some("booted-bad") | Some("bad") => SlotLifecycle::Bad,
        _ => SlotLifecycle::Pending,
    }
}

/// Walk a `Value::Dict` (a{sa{sv}}) of slot name → attribute dict and build
/// [`SlotMetadata`] entries for the slots we recognize.
fn parse_slot_dict(value: &zbus::zvariant::Value, primary: &str) -> Vec<SlotMetadata> {
    use zbus::zvariant::Value;

    let dict = match value {
        Value::Dict(d) => d,
        _ => return Vec::new(),
    };

    let mut out = Vec::new();
    for (k, v) in dict.iter() {
        let key_str = value_to_string(k);
        let slot_name = match key_str.as_str() {
            "rootfs_a" | "rootfs.a" => SlotName::RootfsA,
            "rootfs_b" | "rootfs.b" => SlotName::RootfsB,
            "recovery" => SlotName::Recovery,
            _ => continue,
        };
        let inner = match v {
            Value::Dict(d) => d,
            _ => continue,
        };
        let state = dict_get_str(inner, "state");
        let version = dict_get_str(inner, "bundle.version").unwrap_or_else(|| "unknown".to_string());
        let source_sha = dict_get_str(inner, "bundle.compatible").unwrap_or_default();
        let rootfs_digest = dict_get_str(inner, "bundle.sha256").unwrap_or_default();
        let boot_digest = dict_get_str(inner, "boot.digest").unwrap_or_default();
        let boot_attempts = dict_get_u64(inner, "boot.attempts.remaining").unwrap_or(0) as u32;
        let installed_at = dict_get_str(inner, "installed.timestamp").unwrap_or_default();
        let activated_at = dict_get_str(inner, "activated.timestamp");

        let active = key_str == primary;
        let lifecycle = if active {
            SlotLifecycle::Good
        } else {
            parse_slot_status(state.as_deref())
        };
        let committed_at = if lifecycle == SlotLifecycle::Good {
            Some(activated_at.unwrap_or_default())
        } else {
            None
        };
        out.push(SlotMetadata {
            slot_name,
            slot_status: lifecycle,
            version,
            source_sha,
            rootfs_digest,
            boot_digest,
            boot_attempts_remaining: boot_attempts,
            installed_at,
            committed_at,
        });
    }
    out
}

/// Look up a key in a `Value::Dict` and return its string value (if any).
fn dict_get_str(dict: &zbus::zvariant::Dict<'_, '_>, key: &str) -> Option<String> {
    for (k, v) in dict.iter() {
        if value_to_string(k) == key {
            return Some(value_to_string(v));
        }
    }
    None
}

/// Look up a key in a `Value::Dict` and return its u64 value (if any).
fn dict_get_u64(dict: &zbus::zvariant::Dict<'_, '_>, key: &str) -> Option<u64> {
    for (k, v) in dict.iter() {
        if value_to_string(k) == key {
            return value_to_u64(v);
        }
    }
    None
}

/// Best-effort conversion of a `Value` to a `String`.
fn value_to_string(v: &zbus::zvariant::Value) -> String {
    use zbus::zvariant::Value;
    match v {
        Value::Str(s) => s.to_string(),
        Value::U8(n) => n.to_string(),
        Value::U16(n) => n.to_string(),
        Value::U32(n) => n.to_string(),
        Value::U64(n) => n.to_string(),
        Value::I16(n) => n.to_string(),
        Value::I32(n) => n.to_string(),
        Value::I64(n) => n.to_string(),
        Value::F64(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

/// Best-effort conversion of a `Value` to a `u64`.
fn value_to_u64(v: &zbus::zvariant::Value) -> Option<u64> {
    use zbus::zvariant::Value;
    match v {
        Value::U8(n) => Some(*n as u64),
        Value::U16(n) => Some(*n as u64),
        Value::U32(n) => Some(*n as u64),
        Value::U64(n) => Some(*n),
        Value::I16(n) => Some(*n as u64),
        Value::I32(n) => Some(*n as u64),
        Value::I64(n) => Some(*n as u64),
        Value::F64(n) => Some(*n as u64),
        Value::Str(s) => s.parse().ok(),
        _ => None,
    }
}

/// Extract the percentage (0..=100) from a `Value` representing RAUC's
/// Progress struct `(u32, u32, String)`.
fn extract_progress_percent(v: &zbus::zvariant::Value) -> f32 {
    use zbus::zvariant::Value;
    match v {
        // Struct shape: (percentage, depth, description).
        Value::Structure(s) => {
            let fields = s.fields();
            if let Some(first) = fields.first() {
                if let Some(pct) = value_to_u64(first) {
                    return (pct as f32) / 100.0;
                }
            }
            0.0
        }
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_dbus_name_mapping() {
        assert_eq!(slot_dbus_name(&SlotName::RootfsA), "rootfs.a");
        assert_eq!(slot_dbus_name(&SlotName::RootfsB), "rootfs.b");
        assert_eq!(slot_dbus_name(&SlotName::Recovery), "recovery");
    }

    #[test]
    fn parse_slot_status_known_states() {
        assert_eq!(parse_slot_status(Some("booted")), SlotLifecycle::Good);
        assert_eq!(parse_slot_status(Some("active")), SlotLifecycle::Good);
        assert_eq!(parse_slot_status(Some("inactive")), SlotLifecycle::Good);
        assert_eq!(parse_slot_status(Some("booted-bad")), SlotLifecycle::Bad);
        assert_eq!(parse_slot_status(Some("bad")), SlotLifecycle::Bad);
        assert_eq!(parse_slot_status(None), SlotLifecycle::Pending);
        assert_eq!(parse_slot_status(Some("unknown")), SlotLifecycle::Pending);
    }

    #[test]
    fn rauc_constants_match_spec() {
        assert_eq!(RAUC_BUS_NAME, "de.pengutronix.rauc");
        assert_eq!(RAUC_OBJECT_PATH, "/");
    }

    #[test]
    fn value_to_string_handles_basic_types() {
        use zbus::zvariant::Value;
        assert_eq!(value_to_string(&Value::Str("hello".into())), "hello");
        assert_eq!(value_to_string(&Value::U32(42)), "42");
        assert_eq!(value_to_string(&Value::Bool(true)), "true");
    }

    #[test]
    fn value_to_u64_handles_int_types() {
        use zbus::zvariant::Value;
        assert_eq!(value_to_u64(&Value::U32(42)), Some(42));
        assert_eq!(value_to_u64(&Value::U64(1_000_000)), Some(1_000_000));
        assert_eq!(value_to_u64(&Value::Str("123".into())), Some(123));
        assert_eq!(value_to_u64(&Value::Str("not-a-number".into())), None);
    }

    #[test]
    fn extract_progress_percent_from_non_structure() {
        use zbus::zvariant::Value;
        // Non-structure values fall through to the default arm → 0.0.
        assert_eq!(extract_progress_percent(&Value::U32(50)), 0.0);
        assert_eq!(extract_progress_percent(&Value::Str("installing".into())), 0.0);
        assert_eq!(extract_progress_percent(&Value::Bool(true)), 0.0);
    }
}
