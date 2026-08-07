//! 决策审计 + 遥测快照落盘。

use crate::resource::telemetry::TelemetrySnapshot;
use crate::resource::{DECISIONS_EVIDENCE_REL, TELEMETRY_EVIDENCE_REL};
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub ts: String,
    pub trigger: String,
    pub target: String,
    pub knob: String,
    pub from: String,
    pub to: String,
    pub reason: String,
}

pub fn write_telemetry_snapshot(storage: &Path, snap: &TelemetrySnapshot) -> std::io::Result<()> {
    let path = storage.join(TELEMETRY_EVIDENCE_REL);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    let body = serde_json::to_vec_pretty(snap)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)
}

pub fn append_decision(storage: &Path, rec: &DecisionRecord) -> std::io::Result<()> {
    let path = storage.join(DECISIONS_EVIDENCE_REL);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let line = serde_json::to_string(rec)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(f, "{line}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::telemetry::{PsiSnapshot, TelemetrySnapshot};

    #[test]
    fn telemetry_and_decision_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "agentx-audit-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let snap = TelemetrySnapshot {
            ts: "t".into(),
            trigger: "tick".into(),
            psi: PsiSnapshot {
                cpu_some_avg10: Some(1.0),
                ..Default::default()
            },
            tiers: vec![],
            gpu_summary: "none".into(),
            note: "test".into(),
        };
        write_telemetry_snapshot(&dir, &snap).unwrap();
        assert!(dir.join(TELEMETRY_EVIDENCE_REL).exists());
        append_decision(
            &dir,
            &DecisionRecord {
                ts: "t".into(),
                trigger: "psi_cpu".into(),
                target: "background".into(),
                knob: "cpu.max".into(),
                from: "50%".into(),
                to: "25%".into(),
                reason: "test".into(),
            },
        )
        .unwrap();
        let body = std::fs::read_to_string(dir.join(DECISIONS_EVIDENCE_REL)).unwrap();
        assert!(body.contains("cpu.max"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
