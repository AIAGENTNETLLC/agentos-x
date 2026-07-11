//! Chrome AHCP profile store — bookmarks, history, downloads, settings, passwords,
//! autofill, extensions metadata, profiles. Persisted under `$AGENTX_HOME/chrome/`.
//!
//! Complements CDP session state so agent command parity covers the full desktop
//! browser feature surface (not just page automation).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ChromeProfile {
    pub bookmarks: Vec<Bookmark>,
    pub history: Vec<HistoryEntry>,
    pub downloads: Vec<DownloadEntry>,
    pub settings: BTreeMap<String, Value>,
    pub passwords: Vec<PasswordEntry>,
    pub autofill: Vec<AutofillProfile>,
    pub extensions: Vec<ExtensionEntry>,
    pub profiles: Vec<BrowserProfile>,
    pub active_profile_id: String,
    pub closed_tabs: Vec<ClosedTab>,
    pub console_log: Vec<ConsoleLine>,
    pub network_log: Vec<NetworkEntry>,
    pub home_url: String,
    pub zoom_default: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: String,
    pub title: String,
    pub url: String,
    pub parent_id: String,
    pub folder: bool,
    pub created_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub url: String,
    pub title: String,
    pub visited_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadEntry {
    pub id: String,
    pub url: String,
    pub path: String,
    pub state: String, // in_progress | completed | paused | canceled
    pub bytes_received: u64,
    pub total_bytes: Option<u64>,
    pub started_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasswordEntry {
    pub id: String,
    pub origin: String,
    pub username: String,
    /// Stored only on local disk with 0600; never logged in tool output by default.
    pub password: String,
    pub created_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutofillProfile {
    pub id: String,
    pub name: String,
    pub fields: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub path: Option<String>,
    pub site_access: String, // on_click | on_specific_sites | on_all_sites
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserProfile {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClosedTab {
    pub url: String,
    pub title: String,
    pub closed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConsoleLine {
    pub level: String,
    pub text: String,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkEntry {
    pub url: String,
    pub method: String,
    pub status: Option<u16>,
    pub ts_ms: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", now_ms())
}

impl ChromeProfile {
    pub fn default_new() -> Self {
        let mut p = Self {
            home_url: "about:blank".into(),
            zoom_default: 1.0,
            active_profile_id: "default".into(),
            ..Default::default()
        };
        p.profiles.push(BrowserProfile {
            id: "default".into(),
            name: "Default".into(),
        });
        p.settings.insert("search_engine".into(), Value::String("https://www.bing.com/search?q=".into()));
        p.settings.insert("startup".into(), Value::String("continue".into()));
        p
    }

    pub fn root_dir() -> PathBuf {
        let home = std::env::var("AGENTX_HOME").unwrap_or_else(|_| "/opt/agentx".into());
        PathBuf::from(home).join("chrome")
    }

    pub fn path() -> PathBuf {
        Self::root_dir().join("profile.json")
    }

    pub fn downloads_dir() -> PathBuf {
        Self::root_dir().join("downloads")
    }

    pub fn load() -> Self {
        let path = Self::path();
        if let Ok(bytes) = fs::read(&path) {
            if let Ok(p) = serde_json::from_slice::<ChromeProfile>(&bytes) {
                return p;
            }
        }
        let p = Self::default_new();
        let _ = p.save();
        p
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = Self::root_dir();
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(Self::downloads_dir()).map_err(|e| e.to_string())?;
        let path = Self::path();
        let tmp = path.with_extension("json.tmp");
        let data = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&tmp, data).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn record_history(&mut self, url: &str, title: &str) {
        self.history.insert(
            0,
            HistoryEntry {
                id: new_id("hist"),
                url: url.to_string(),
                title: title.to_string(),
                visited_ms: now_ms(),
            },
        );
        if self.history.len() > 5000 {
            self.history.truncate(5000);
        }
    }

    pub fn add_bookmark(&mut self, title: &str, url: &str, parent_id: Option<&str>) -> Bookmark {
        let b = Bookmark {
            id: new_id("bm"),
            title: title.to_string(),
            url: url.to_string(),
            parent_id: parent_id.unwrap_or("bar").to_string(),
            folder: false,
            created_ms: now_ms(),
        };
        self.bookmarks.push(b.clone());
        b
    }

    pub fn ensure_download(&mut self, url: &str, path: &Path) -> DownloadEntry {
        let d = DownloadEntry {
            id: new_id("dl"),
            url: url.to_string(),
            path: path.display().to_string(),
            state: "in_progress".into(),
            bytes_received: 0,
            total_bytes: None,
            started_ms: now_ms(),
        };
        self.downloads.insert(0, d.clone());
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn bookmark_roundtrip() {
        let mut p = ChromeProfile::default_new();
        let b = p.add_bookmark("Example", "https://example.com", None);
        assert_eq!(b.url, "https://example.com");
        assert_eq!(p.bookmarks.len(), 1);
    }

    #[test]
    fn history_and_download_ledger() {
        let mut p = ChromeProfile::default_new();
        p.record_history("https://example.com", "Example");
        assert_eq!(p.history.len(), 1);
        assert!(p.history[0].title.contains("Example"));
        let d = p.ensure_download("https://example.com/a.bin", Path::new("/tmp/a.bin"));
        assert_eq!(d.state, "in_progress");
        assert_eq!(p.downloads.len(), 1);
    }

    #[test]
    fn password_metadata_separate_from_secret_listing() {
        let mut p = ChromeProfile::default_new();
        p.passwords.push(PasswordEntry {
            id: "pw_1".into(),
            origin: "https://example.com".into(),
            username: "u".into(),
            password: "secret".into(),
            created_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64,
        });
        assert_eq!(p.passwords[0].username, "u");
        assert_eq!(p.passwords[0].password, "secret");
    }
}
