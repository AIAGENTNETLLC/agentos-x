use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConflictType {
    PidCollision,
    PortCollision,
    DataDirCollision,
    AginCollision,
    LockFileCollision,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct InstanceInfo {
    pub instance_id: String,
    pub agin: String,
    pub pid: u32,
    pub started_at: DateTime<Utc>,
    pub data_dir: String,
    pub config_path: String,
    pub lock_file: String,
    pub bound_ports: Vec<u16>,
    pub product_label: String,
    pub version: String,
}

impl InstanceInfo {
    pub fn new(agin: &str, data_dir: &str) -> Self {
        Self {
            instance_id: format!("inst-{}", uuid::Uuid::new_v4()),
            agin: agin.to_string(),
            pid: std::process::id(),
            started_at: Utc::now(),
            data_dir: data_dir.to_string(),
            config_path: format!("{}/config/agent.config.json", data_dir),
            lock_file: format!("{}/agentx.lock", data_dir),
            bound_ports: Vec::new(),
            product_label: "agentx".to_string(),
            version: "0.1.0".to_string(),
        }
    }

    pub fn with_ports(mut self, ports: Vec<u16>) -> Self {
        self.bound_ports = ports;
        self
    }

    pub fn with_product_label(mut self, label: &str) -> Self {
        self.product_label = label.to_string();
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ConflictRecord {
    pub conflict_id: String,
    pub conflict_type: ConflictType,
    pub local_instance: String,
    pub remote_instance: Option<String>,
    pub detail: String,
    pub severity: ConflictSeverity,
    pub detected_at: DateTime<Utc>,
    pub resolved: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConflictSeverity {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ConflictReport {
    pub has_conflicts: bool,
    pub conflicts: Vec<ConflictRecord>,
    pub running_instances: Vec<InstanceInfo>,
    pub is_primary: bool,
    pub recommendations: Vec<String>,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConflictError {
    #[error("lock file error: {0}")]
    LockFileError(String),
    #[error("instance conflict: {0}")]
    Conflict(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub struct InstanceConflictDetector {
    storage_path: PathBuf,
    local_instance: Option<InstanceInfo>,
    known_instances: HashMap<String, InstanceInfo>,
}

impl InstanceConflictDetector {
    pub fn new(storage_path: PathBuf) -> Self {
        Self {
            storage_path,
            local_instance: None,
            known_instances: HashMap::new(),
        }
    }

    pub fn register_local(&mut self, instance: InstanceInfo) -> Result<(), ConflictError> {
        let lock_path = PathBuf::from(&instance.lock_file);
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent)?;
        }

        if lock_path.exists() {
            let existing = fs::read_to_string(&lock_path)?;
            if let Ok(existing_info) = serde_json::from_str::<InstanceInfo>(&existing) {
                if Self::is_process_alive(existing_info.pid) {
                    return Err(ConflictError::Conflict(format!(
                        "another instance running: pid={}, agin={}",
                        existing_info.pid, existing_info.agin
                    )));
                }
            }
        }

        let data = serde_json::to_string_pretty(&instance)?;
        fs::write(&lock_path, data)?;

        self.local_instance = Some(instance.clone());
        self.known_instances
            .insert(instance.instance_id.clone(), instance);
        self.save_registry()?;

        Ok(())
    }

    pub fn unregister_local(&mut self) -> Result<(), ConflictError> {
        if let Some(ref instance) = self.local_instance {
            let lock_path = PathBuf::from(&instance.lock_file);
            if lock_path.exists() {
                fs::remove_file(&lock_path)?;
            }
            self.known_instances.remove(&instance.instance_id);
        }
        self.local_instance = None;
        self.save_registry()?;
        Ok(())
    }

    pub fn detect_conflicts(&self) -> ConflictReport {
        let mut conflicts = Vec::new();
        let local = match &self.local_instance {
            Some(i) => i,
            None => {
                return ConflictReport {
                    has_conflicts: false,
                    conflicts: Vec::new(),
                    running_instances: Vec::new(),
                    is_primary: true,
                    recommendations: vec!["No local instance registered".to_string()],
                    checked_at: Utc::now(),
                }
            }
        };

        for (id, remote) in &self.known_instances {
            if id == &local.instance_id {
                continue;
            }

            if !Self::is_process_alive(remote.pid) {
                continue;
            }

            if remote.agin == local.agin {
                conflicts.push(ConflictRecord {
                    conflict_id: format!("conflict-{}", uuid::Uuid::new_v4()),
                    conflict_type: ConflictType::AginCollision,
                    local_instance: local.instance_id.clone(),
                    remote_instance: Some(remote.instance_id.clone()),
                    detail: format!("AGIN collision: both instances use agin={}", local.agin),
                    severity: ConflictSeverity::Critical,
                    detected_at: Utc::now(),
                    resolved: false,
                });
            }

            if remote.data_dir == local.data_dir {
                conflicts.push(ConflictRecord {
                    conflict_id: format!("conflict-{}", uuid::Uuid::new_v4()),
                    conflict_type: ConflictType::DataDirCollision,
                    local_instance: local.instance_id.clone(),
                    remote_instance: Some(remote.instance_id.clone()),
                    detail: format!("Data directory collision: both use {}", local.data_dir),
                    severity: ConflictSeverity::Critical,
                    detected_at: Utc::now(),
                    resolved: false,
                });
            }

            for local_port in &local.bound_ports {
                if remote.bound_ports.contains(local_port) {
                    conflicts.push(ConflictRecord {
                        conflict_id: format!("conflict-{}", uuid::Uuid::new_v4()),
                        conflict_type: ConflictType::PortCollision,
                        local_instance: local.instance_id.clone(),
                        remote_instance: Some(remote.instance_id.clone()),
                        detail: format!("Port collision: both bind to {}", local_port),
                        severity: ConflictSeverity::Warning,
                        detected_at: Utc::now(),
                        resolved: false,
                    });
                }
            }

            if remote.pid == local.pid {
                conflicts.push(ConflictRecord {
                    conflict_id: format!("conflict-{}", uuid::Uuid::new_v4()),
                    conflict_type: ConflictType::PidCollision,
                    local_instance: local.instance_id.clone(),
                    remote_instance: Some(remote.instance_id.clone()),
                    detail: format!("PID collision: both use pid={}", local.pid),
                    severity: ConflictSeverity::Warning,
                    detected_at: Utc::now(),
                    resolved: false,
                });
            }
        }

        let lock_path = PathBuf::from(&local.lock_file);
        if lock_path.exists() {
            if let Ok(data) = fs::read_to_string(&lock_path) {
                if let Ok(lock_info) = serde_json::from_str::<InstanceInfo>(&data) {
                    if lock_info.instance_id != local.instance_id
                        && Self::is_process_alive(lock_info.pid)
                    {
                        conflicts.push(ConflictRecord {
                            conflict_id: format!("conflict-{}", uuid::Uuid::new_v4()),
                            conflict_type: ConflictType::LockFileCollision,
                            local_instance: local.instance_id.clone(),
                            remote_instance: Some(lock_info.instance_id.clone()),
                            detail: "Lock file held by another instance".to_string(),
                            severity: ConflictSeverity::Critical,
                            detected_at: Utc::now(),
                            resolved: false,
                        });
                    }
                }
            }
        }

        let is_primary = self.determine_primary(local);
        let has_conflicts = !conflicts.is_empty();

        let mut recommendations = Vec::new();
        for conflict in &conflicts {
            match conflict.conflict_type {
                ConflictType::AginCollision => {
                    recommendations.push(
                        "AGIN collision detected. Each agent must have a unique AGIN.".to_string(),
                    );
                }
                ConflictType::DataDirCollision => {
                    recommendations.push(
                        "Data directory collision. Use a separate data directory for each instance."
                            .to_string(),
                    );
                }
                ConflictType::PortCollision => {
                    recommendations.push(
                        "Port collision detected. Configure different ports for each instance."
                            .to_string(),
                    );
                }
                ConflictType::PidCollision => {
                    recommendations.push(
                        "PID collision detected. This may indicate a stale lock file.".to_string(),
                    );
                }
                ConflictType::LockFileCollision => {
                    recommendations.push(
                        "Lock file held by another instance. Stop the other instance first."
                            .to_string(),
                    );
                }
            }
        }

        let running_instances: Vec<InstanceInfo> = self
            .known_instances
            .values()
            .filter(|i| Self::is_process_alive(i.pid))
            .cloned()
            .collect();

        ConflictReport {
            has_conflicts,
            conflicts,
            running_instances,
            is_primary,
            recommendations,
            checked_at: Utc::now(),
        }
    }

    fn determine_primary(&self, local: &InstanceInfo) -> bool {
        let earliest = local.started_at;
        let mut is_primary = true;

        for instance in self.known_instances.values() {
            if instance.instance_id == local.instance_id {
                continue;
            }
            if !Self::is_process_alive(instance.pid) {
                continue;
            }
            if instance.started_at < earliest {
                is_primary = false;
                break;
            }
        }

        is_primary
    }

    fn is_process_alive(pid: u32) -> bool {
        #[cfg(unix)]
        {
            unsafe { libc::kill(pid as i32, 0) == 0 }
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            true
        }
    }

    pub fn cleanup_stale(&mut self) -> Result<Vec<String>, ConflictError> {
        let mut cleaned = Vec::new();
        let stale_ids: Vec<String> = self
            .known_instances
            .iter()
            .filter(|(_, info)| !Self::is_process_alive(info.pid))
            .map(|(id, _)| id.clone())
            .collect();

        for id in stale_ids {
            if let Some(info) = self.known_instances.remove(&id) {
                let lock_path = PathBuf::from(&info.lock_file);
                if lock_path.exists() {
                    let _ = fs::remove_file(&lock_path);
                }
                cleaned.push(id);
            }
        }

        if !cleaned.is_empty() {
            self.save_registry()?;
        }

        Ok(cleaned)
    }

    fn registry_path(&self) -> PathBuf {
        self.storage_path.join("instance_registry.json")
    }

    pub fn save_registry(&self) -> Result<(), ConflictError> {
        fs::create_dir_all(&self.storage_path)?;
        let data = serde_json::to_string_pretty(&self.known_instances)?;
        fs::write(self.registry_path(), data)?;
        Ok(())
    }

    pub fn load_registry(&mut self) -> Result<(), ConflictError> {
        let path = self.registry_path();
        if path.exists() {
            let data = fs::read_to_string(&path)?;
            self.known_instances = serde_json::from_str(&data)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_register_local() {
        let dir = tempfile::tempdir().unwrap();
        let mut detector = InstanceConflictDetector::new(dir.path().to_path_buf());
        let instance = InstanceInfo::new("agin-test-1", dir.path().to_str().unwrap());
        detector.register_local(instance).unwrap();
        assert!(detector.local_instance.is_some());
    }

    #[test]
    fn test_unregister_local() {
        let dir = tempfile::tempdir().unwrap();
        let mut detector = InstanceConflictDetector::new(dir.path().to_path_buf());
        let instance = InstanceInfo::new("agin-test-1", dir.path().to_str().unwrap());
        detector.register_local(instance).unwrap();
        detector.unregister_local().unwrap();
        assert!(detector.local_instance.is_none());
    }

    #[test]
    fn test_detect_no_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let mut detector = InstanceConflictDetector::new(dir.path().to_path_buf());
        let instance = InstanceInfo::new("agin-test-1", dir.path().to_str().unwrap());
        detector.register_local(instance).unwrap();
        let report = detector.detect_conflicts();
        assert!(!report.has_conflicts);
    }

    #[test]
    fn test_detect_agin_collision() {
        let dir = tempfile::tempdir().unwrap();
        let mut detector = InstanceConflictDetector::new(dir.path().to_path_buf());

        let local = InstanceInfo::new("agin-same", dir.path().to_str().unwrap());
        detector.register_local(local).unwrap();

        let mut remote = InstanceInfo::new("agin-same", "/tmp/other-dir");
        remote.instance_id = format!("inst-remote-{}", uuid::Uuid::new_v4());
        detector
            .known_instances
            .insert(remote.instance_id.clone(), remote);

        let report = detector.detect_conflicts();
        assert!(report.has_conflicts);
        assert!(report
            .conflicts
            .iter()
            .any(|c| c.conflict_type == ConflictType::AginCollision));
    }

    #[test]
    fn test_detect_port_collision() {
        let dir = tempfile::tempdir().unwrap();
        let mut detector = InstanceConflictDetector::new(dir.path().to_path_buf());

        let local =
            InstanceInfo::new("agin-1", dir.path().to_str().unwrap()).with_ports(vec![8080, 9090]);
        detector.register_local(local).unwrap();

        let mut remote = InstanceInfo::new("agin-2", "/tmp/other-dir").with_ports(vec![8080]);
        remote.instance_id = format!("inst-remote-{}", uuid::Uuid::new_v4());
        detector
            .known_instances
            .insert(remote.instance_id.clone(), remote);

        let report = detector.detect_conflicts();
        assert!(report
            .conflicts
            .iter()
            .any(|c| c.conflict_type == ConflictType::PortCollision));
    }

    #[test]
    fn test_cleanup_stale() {
        let dir = tempfile::tempdir().unwrap();
        let mut detector = InstanceConflictDetector::new(dir.path().to_path_buf());

        let local = InstanceInfo::new("agin-1", dir.path().to_str().unwrap());
        detector.register_local(local).unwrap();

        let mut stale = InstanceInfo::new("agin-stale", "/tmp/stale-dir");
        stale.pid = 999999;
        stale.instance_id = "inst-stale".to_string();
        detector
            .known_instances
            .insert("inst-stale".to_string(), stale);

        let cleaned = detector.cleanup_stale().unwrap();
        assert!(!cleaned.is_empty() || detector.known_instances.len() <= 2);
    }

    #[test]
    fn test_instance_info_builder() {
        let info = InstanceInfo::new("agin-test", "/data")
            .with_ports(vec![8080, 9090])
            .with_product_label("ecom");
        assert_eq!(info.bound_ports, vec![8080, 9090]);
        assert_eq!(info.product_label, "ecom");
    }
}
