//! AgentOS X 系统维生闭环（OS 产品默认能力 · 非 AGPK 可选探测）。
//!
//! 闭环：采集（CPU/内存/磁盘）→ 阈值评估 → 策略内处置（安全路径清理）→ 回执落盘。
//! 深度硬件盘点 / 外部 exporter 等按需能力不在此模块（见 delivery 维生边界文档）。
//!
//! 设计纪律：
//! - 默认保守：只清 AGENTX_HOME 下明确缓存/临时路径；不触用户家目录业务数据
//! - 高风险删除默认 dry-run（配置可开 auto_apply_safe）
//! - 任何自动处置写 receipt JSON + HealthReport evidence
//! - 非 Linux：采集字段为空，仍可跑状态机与配置加载（本机短链可测）

use crate::dashboard_probe::{self, VitalsSnapshot};
use crate::evidence::{DeliveryEvidence, EvidenceStore, EvidenceType};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 默认配置路径（相对 AGENTX_HOME）。
pub const CONFIG_REL: &str = "housekeep.json";
/// 最近状态快照（相对 AGENTX_HOME）。
pub const STATUS_REL: &str = "housekeep/status.json";
/// 回执目录（相对 AGENTX_HOME）。
pub const RECEIPTS_REL: &str = "housekeep/receipts";

/// 出厂默认策略（可被 housekeep.json 覆盖）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HousekeepConfig {
    /// 周期秒数（daemon / timer 目标间隔）。
    #[serde(default = "default_interval_secs")]
    pub interval_secs: u64,
    /// 根挂载点（磁盘采集）。
    #[serde(default = "default_root_mount")]
    pub root_mount: String,
    /// 额外监测挂载点（如 /var、/home）。
    #[serde(default)]
    pub extra_mounts: Vec<String>,
    /// 磁盘 used% ≥ 此值 → warn。
    #[serde(default = "default_disk_warn")]
    pub disk_warn_pct: f32,
    /// 磁盘 used% ≥ 此值 → critical + 触发安全清理尝试。
    #[serde(default = "default_disk_crit")]
    pub disk_crit_pct: f32,
    /// 内存 used% ≥ 此值 → warn。
    #[serde(default = "default_mem_warn")]
    pub mem_warn_pct: f32,
    /// 内存 used% ≥ 此值 → critical（默认只告警，不杀进程）。
    #[serde(default = "default_mem_crit")]
    pub mem_crit_pct: f32,
    /// CPU% ≥ 此值 → warn（采样后瞬时值）。
    #[serde(default = "default_cpu_warn")]
    pub cpu_warn_pct: f32,
    /// CPU% ≥ 此值 → critical。
    #[serde(default = "default_cpu_crit")]
    pub cpu_crit_pct: f32,
    /// 是否在达阈值时对安全路径执行真实删除（否则 dry-run）。
    #[serde(default)]
    pub auto_apply_safe: bool,
    /// 是否启用闭环（false 则只写 idle status）。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 缓存目录下文件超过 N 天可清。
    #[serde(default = "default_cache_max_age_days")]
    pub cache_max_age_days: u64,
    /// tmp 目录下文件超过 N 小时可清。
    #[serde(default = "default_tmp_max_age_hours")]
    pub tmp_max_age_hours: u64,
    /// CPU 采样间隔 ms（交给 dashboard_probe）。
    #[serde(default = "default_cpu_sample_ms")]
    pub cpu_sample_ms: u64,
}

fn default_interval_secs() -> u64 {
    60
}
fn default_root_mount() -> String {
    "/".into()
}
fn default_disk_warn() -> f32 {
    85.0
}
fn default_disk_crit() -> f32 {
    95.0
}
fn default_mem_warn() -> f32 {
    85.0
}
fn default_mem_crit() -> f32 {
    95.0
}
fn default_cpu_warn() -> f32 {
    90.0
}
fn default_cpu_crit() -> f32 {
    98.0
}
fn default_true() -> bool {
    true
}
fn default_cache_max_age_days() -> u64 {
    7
}
fn default_tmp_max_age_hours() -> u64 {
    24
}
fn default_cpu_sample_ms() -> u64 {
    200
}

impl Default for HousekeepConfig {
    fn default() -> Self {
        Self {
            interval_secs: default_interval_secs(),
            root_mount: default_root_mount(),
            extra_mounts: Vec::new(),
            disk_warn_pct: default_disk_warn(),
            disk_crit_pct: default_disk_crit(),
            mem_warn_pct: default_mem_warn(),
            mem_crit_pct: default_mem_crit(),
            cpu_warn_pct: default_cpu_warn(),
            cpu_crit_pct: default_cpu_crit(),
            auto_apply_safe: false,
            enabled: true,
            cache_max_age_days: default_cache_max_age_days(),
            tmp_max_age_hours: default_tmp_max_age_hours(),
            cpu_sample_ms: default_cpu_sample_ms(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertLevel {
    Ok,
    Warn,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MountUsage {
    pub mount: String,
    pub total_bytes: Option<u64>,
    pub used_bytes: Option<u64>,
    pub used_pct: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertItem {
    pub dimension: String,
    pub level: AlertLevel,
    pub message: String,
    pub value_pct: Option<f32>,
    pub threshold_pct: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupAction {
    pub path: String,
    pub bytes_reclaimed: u64,
    pub files_removed: u64,
    pub dry_run: bool,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HousekeepReceipt {
    pub receipt_id: String,
    pub policy_id: String,
    pub ran_at: DateTime<Utc>,
    pub agentx_home: String,
    pub vitals: VitalsSnapshotSerde,
    pub mounts: Vec<MountUsage>,
    pub alerts: Vec<AlertItem>,
    pub overall: AlertLevel,
    pub cleanup: Vec<CleanupAction>,
    pub auto_apply_safe: bool,
}

/// Vitals 的可序列化投影（dashboard_probe 的 VitalsSnapshot 未 derive Serialize）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VitalsSnapshotSerde {
    pub cpu_percent: Option<f32>,
    pub mem_used_bytes: Option<u64>,
    pub mem_total_bytes: Option<u64>,
    pub disk_used_bytes: Option<u64>,
    pub disk_total_bytes: Option<u64>,
    pub uptime_secs: Option<u64>,
}

impl From<&VitalsSnapshot> for VitalsSnapshotSerde {
    fn from(v: &VitalsSnapshot) -> Self {
        Self {
            cpu_percent: v.cpu_percent,
            mem_used_bytes: v.mem_used_bytes,
            mem_total_bytes: v.mem_total_bytes,
            disk_used_bytes: v.disk_used_bytes,
            disk_total_bytes: v.disk_total_bytes,
            uptime_secs: v.uptime_secs,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HousekeepStatus {
    pub enabled: bool,
    pub last_run: Option<DateTime<Utc>>,
    pub last_overall: Option<AlertLevel>,
    pub last_receipt_id: Option<String>,
    pub last_error: Option<String>,
    pub config: HousekeepConfig,
    pub last_vitals: Option<VitalsSnapshotSerde>,
    pub last_alerts: Vec<AlertItem>,
}

/// 加载配置：不存在则写默认并返回默认。
pub fn load_or_init_config(agentx_home: &Path) -> HousekeepConfig {
    let path = agentx_home.join(CONFIG_REL);
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(cfg) = serde_json::from_str::<HousekeepConfig>(&raw) {
            return cfg;
        }
    }
    let cfg = HousekeepConfig::default();
    let _ = fs::create_dir_all(agentx_home);
    let _ = fs::write(
        &path,
        serde_json::to_string_pretty(&cfg).unwrap_or_else(|_| "{}".into()),
    );
    cfg
}

pub fn load_status(agentx_home: &Path) -> Option<HousekeepStatus> {
    let path = agentx_home.join(STATUS_REL);
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

fn save_status(agentx_home: &Path, status: &HousekeepStatus) {
    let path = agentx_home.join(STATUS_REL);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(
        path,
        serde_json::to_string_pretty(status).unwrap_or_else(|_| "{}".into()),
    );
}

fn pct(used: u64, total: u64) -> Option<f32> {
    if total == 0 {
        return None;
    }
    Some((used as f64 / total as f64 * 100.0) as f32)
}

fn level_max(a: AlertLevel, b: AlertLevel) -> AlertLevel {
    use AlertLevel::*;
    match (a, b) {
        (Critical, _) | (_, Critical) => Critical,
        (Warn, _) | (_, Warn) => Warn,
        _ => Ok,
    }
}

/// 纯函数：根据 vitals + 配置生成告警列表与整体级别。
pub fn evaluate_alerts(vitals: &VitalsSnapshotSerde, cfg: &HousekeepConfig) -> (Vec<AlertItem>, AlertLevel) {
    let mut alerts = Vec::new();
    let mut overall = AlertLevel::Ok;

    if let (Some(used), Some(total)) = (vitals.disk_used_bytes, vitals.disk_total_bytes) {
        if let Some(p) = pct(used, total) {
            let (level, thr) = if p >= cfg.disk_crit_pct {
                (AlertLevel::Critical, cfg.disk_crit_pct)
            } else if p >= cfg.disk_warn_pct {
                (AlertLevel::Warn, cfg.disk_warn_pct)
            } else {
                (AlertLevel::Ok, cfg.disk_warn_pct)
            };
            if level != AlertLevel::Ok {
                overall = level_max(overall, level);
                alerts.push(AlertItem {
                    dimension: "disk".into(),
                    level,
                    message: format!("root mount disk used {p:.1}% (threshold {thr}%)"),
                    value_pct: Some(p),
                    threshold_pct: Some(thr),
                });
            }
        }
    }

    if let (Some(used), Some(total)) = (vitals.mem_used_bytes, vitals.mem_total_bytes) {
        if let Some(p) = pct(used, total) {
            let (level, thr) = if p >= cfg.mem_crit_pct {
                (AlertLevel::Critical, cfg.mem_crit_pct)
            } else if p >= cfg.mem_warn_pct {
                (AlertLevel::Warn, cfg.mem_warn_pct)
            } else {
                (AlertLevel::Ok, cfg.mem_warn_pct)
            };
            if level != AlertLevel::Ok {
                overall = level_max(overall, level);
                alerts.push(AlertItem {
                    dimension: "memory".into(),
                    level,
                    message: format!("memory used {p:.1}% (threshold {thr}%)"),
                    value_pct: Some(p),
                    threshold_pct: Some(thr),
                });
            }
        }
    }

    if let Some(p) = vitals.cpu_percent {
        let (level, thr) = if p >= cfg.cpu_crit_pct {
            (AlertLevel::Critical, cfg.cpu_crit_pct)
        } else if p >= cfg.cpu_warn_pct {
            (AlertLevel::Warn, cfg.cpu_warn_pct)
        } else {
            (AlertLevel::Ok, cfg.cpu_warn_pct)
        };
        if level != AlertLevel::Ok {
            overall = level_max(overall, level);
            alerts.push(AlertItem {
                dimension: "cpu".into(),
                level,
                message: format!("cpu {p:.1}% (threshold {thr}%)"),
                value_pct: Some(p),
                threshold_pct: Some(thr),
            });
        }
    }

    (alerts, overall)
}

/// 安全清理目标：仅 AGENTX_HOME 下 cache / tmp（及可选 housekeep 自有过期回执归档外的 tmp）。
fn safe_cleanup_roots(agentx_home: &Path) -> Vec<(PathBuf, Duration, &'static str)> {
    vec![
        (
            agentx_home.join("cache"),
            Duration::from_secs(7 * 24 * 3600),
            "agentx_cache",
        ),
        (
            agentx_home.join("tmp"),
            Duration::from_secs(24 * 3600),
            "agentx_tmp",
        ),
        (
            agentx_home.join("browser-cache"),
            Duration::from_secs(7 * 24 * 3600),
            "browser_cache",
        ),
    ]
}

/// 删除目录下超过 max_age 的普通文件（不跟符号链接出目录、不删目录本身）。
pub fn reclaim_old_files(dir: &Path, max_age: Duration, dry_run: bool) -> CleanupAction {
    let mut bytes = 0u64;
    let mut files = 0u64;
    let now = std::time::SystemTime::now();
    if dir.is_dir() {
        if let Ok(entries) = fs::read_dir(dir) {
            for ent in entries.flatten() {
                let path = ent.path();
                // 不跟 symlink
                if path
                    .symlink_metadata()
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(true)
                {
                    continue;
                }
                let meta = match path.metadata() {
                    Ok(m) if m.is_file() => m,
                    _ => continue,
                };
                let aged = meta
                    .modified()
                    .ok()
                    .and_then(|t| now.duration_since(t).ok())
                    .map(|d| d >= max_age)
                    .unwrap_or(false);
                if !aged {
                    continue;
                }
                let len = meta.len();
                if dry_run {
                    bytes = bytes.saturating_add(len);
                    files = files.saturating_add(1);
                } else if fs::remove_file(&path).is_ok() {
                    bytes = bytes.saturating_add(len);
                    files = files.saturating_add(1);
                }
            }
        }
    }
    CleanupAction {
        path: dir.display().to_string(),
        bytes_reclaimed: bytes,
        files_removed: files,
        dry_run,
        note: format!("files older than {max_age:?}"),
    }
}

fn collect_mounts(cfg: &HousekeepConfig, root_vitals: &VitalsSnapshot) -> Vec<MountUsage> {
    let mut out = Vec::new();
    out.push(MountUsage {
        mount: cfg.root_mount.clone(),
        total_bytes: root_vitals.disk_total_bytes,
        used_bytes: root_vitals.disk_used_bytes,
        used_pct: match (root_vitals.disk_used_bytes, root_vitals.disk_total_bytes) {
            (Some(u), Some(t)) => pct(u, t),
            _ => None,
        },
    });
    for m in &cfg.extra_mounts {
        if m == &cfg.root_mount {
            continue;
        }
        #[cfg(target_os = "linux")]
        {
            let v = dashboard_probe::collect_vitals(0, m);
            out.push(MountUsage {
                mount: m.clone(),
                total_bytes: v.disk_total_bytes,
                used_bytes: v.disk_used_bytes,
                used_pct: match (v.disk_used_bytes, v.disk_total_bytes) {
                    (Some(u), Some(t)) => pct(u, t),
                    _ => None,
                },
            });
        }
        #[cfg(not(target_os = "linux"))]
        {
            out.push(MountUsage {
                mount: m.clone(),
                total_bytes: None,
                used_bytes: None,
                used_pct: None,
            });
        }
    }
    out
}

/// 跑一轮维生闭环。
pub fn run_once(agentx_home: &Path, agin: &str, force_cleanup: bool) -> Result<HousekeepReceipt, String> {
    let cfg = load_or_init_config(agentx_home);
    if !cfg.enabled && !force_cleanup {
        let receipt = HousekeepReceipt {
            receipt_id: format!("hk-disabled-{}", Utc::now().timestamp()),
            policy_id: "host_housekeep.v1.disabled".into(),
            ran_at: Utc::now(),
            agentx_home: agentx_home.display().to_string(),
            vitals: VitalsSnapshotSerde::default(),
            mounts: Vec::new(),
            alerts: Vec::new(),
            overall: AlertLevel::Ok,
            cleanup: Vec::new(),
            auto_apply_safe: cfg.auto_apply_safe,
        };
        let status = HousekeepStatus {
            enabled: false,
            last_run: Some(receipt.ran_at),
            last_overall: Some(AlertLevel::Ok),
            last_receipt_id: Some(receipt.receipt_id.clone()),
            last_error: None,
            config: cfg,
            last_vitals: None,
            last_alerts: Vec::new(),
        };
        save_status(agentx_home, &status);
        return Ok(receipt);
    }

    let raw = dashboard_probe::collect_vitals(cfg.cpu_sample_ms, &cfg.root_mount);
    let vitals = VitalsSnapshotSerde::from(&raw);
    let mounts = collect_mounts(&cfg, &raw);
    let (alerts, overall) = evaluate_alerts(&vitals, &cfg);

    // 达 warn 及以上或 force：对安全路径清理；真实删除仅当 auto_apply_safe 或 force
    let should_cleanup = force_cleanup
        || matches!(overall, AlertLevel::Warn | AlertLevel::Critical)
        || cfg.auto_apply_safe;
    let dry_run = if force_cleanup {
        false
    } else {
        !cfg.auto_apply_safe
    };

    let mut cleanup = Vec::new();
    if should_cleanup {
        let mut roots = safe_cleanup_roots(agentx_home);
        // 覆盖配置中的年龄
        if let Some(r) = roots.get_mut(0) {
            r.1 = Duration::from_secs(cfg.cache_max_age_days.saturating_mul(24 * 3600));
        }
        if let Some(r) = roots.get_mut(1) {
            r.1 = Duration::from_secs(cfg.tmp_max_age_hours.saturating_mul(3600));
        }
        for (path, age, _tag) in roots {
            let _ = fs::create_dir_all(&path);
            cleanup.push(reclaim_old_files(&path, age, dry_run));
        }
    }

    let receipt = HousekeepReceipt {
        receipt_id: format!("hk-{}", uuid::Uuid::new_v4()),
        policy_id: "host_housekeep.v1".into(),
        ran_at: Utc::now(),
        agentx_home: agentx_home.display().to_string(),
        vitals: vitals.clone(),
        mounts,
        alerts: alerts.clone(),
        overall,
        cleanup,
        auto_apply_safe: cfg.auto_apply_safe,
    };

    // 落盘 receipt
    let receipt_dir = agentx_home.join(RECEIPTS_REL);
    let _ = fs::create_dir_all(&receipt_dir);
    let receipt_path = receipt_dir.join(format!("{}.json", receipt.receipt_id));
    let _ = fs::write(
        &receipt_path,
        serde_json::to_string_pretty(&receipt).unwrap_or_else(|_| "{}".into()),
    );

    // evidence HealthReport
    let store = EvidenceStore::new(agentx_home.to_path_buf());
    let ev = DeliveryEvidence::new(
        EvidenceType::HealthReport,
        agin,
        env!("CARGO_PKG_VERSION"),
        "host housekeep cycle",
        serde_json::to_value(&receipt).unwrap_or_default(),
    );
    let _ = store.save_evidence(&ev);

    // 轮转：receipts 只保留最近 50 个
    prune_receipts(&receipt_dir, 50);

    let status = HousekeepStatus {
        enabled: cfg.enabled,
        last_run: Some(receipt.ran_at),
        last_overall: Some(overall),
        last_receipt_id: Some(receipt.receipt_id.clone()),
        last_error: None,
        config: cfg,
        last_vitals: Some(vitals),
        last_alerts: alerts,
    };
    save_status(agentx_home, &status);

    // journal-friendly line
    tracing::info!(
        target: "host_housekeep",
        receipt_id = %receipt.receipt_id,
        overall = ?overall,
        alerts = receipt.alerts.len(),
        "host housekeep cycle complete"
    );

    Ok(receipt)
}

fn prune_receipts(dir: &Path, keep: usize) {
    let mut files: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().map(|e| e == "json").unwrap_or(false))
        .collect();
    files.sort();
    if files.len() > keep {
        let drop_n = files.len() - keep;
        for p in files.into_iter().take(drop_n) {
            let _ = fs::remove_file(p);
        }
    }
}

/// daemon 侧节流：距上次成功运行不足 interval 则跳过。
pub fn maybe_run_throttled(agentx_home: &Path, agin: &str) -> Option<HousekeepReceipt> {
    let cfg = load_or_init_config(agentx_home);
    if !cfg.enabled {
        return None;
    }
    if let Some(st) = load_status(agentx_home) {
        if let Some(last) = st.last_run {
            let elapsed = Utc::now().signed_duration_since(last).num_seconds();
            if elapsed >= 0 && (elapsed as u64) < cfg.interval_secs {
                return None;
            }
        }
    }
    run_once(agentx_home, agin, false).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn evaluate_disk_warn_and_crit() {
        let cfg = HousekeepConfig::default();
        let warn = VitalsSnapshotSerde {
            disk_used_bytes: Some(86),
            disk_total_bytes: Some(100),
            ..Default::default()
        };
        let (a, o) = evaluate_alerts(&warn, &cfg);
        assert_eq!(o, AlertLevel::Warn);
        assert!(a.iter().any(|x| x.dimension == "disk"));

        let crit = VitalsSnapshotSerde {
            disk_used_bytes: Some(96),
            disk_total_bytes: Some(100),
            ..Default::default()
        };
        let (_, o2) = evaluate_alerts(&crit, &cfg);
        assert_eq!(o2, AlertLevel::Critical);
    }

    #[test]
    fn reclaim_old_files_with_zero_age() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("old.bin");
        fs::write(&f, vec![0u8; 100]).unwrap();
        // max_age=0 → any existing file is "old enough"
        let act = reclaim_old_files(dir.path(), Duration::from_secs(0), true);
        assert_eq!(act.files_removed, 1);
        assert_eq!(act.bytes_reclaimed, 100);
        assert!(f.exists());
        let act2 = reclaim_old_files(dir.path(), Duration::from_secs(0), false);
        assert_eq!(act2.files_removed, 1);
        assert!(!f.exists());
    }

    #[test]
    fn run_once_writes_receipt_and_status() {
        let dir = tempdir().unwrap();
        let home = dir.path();
        let r = run_once(home, "agin-test", false).expect("run");
        assert!(home.join(STATUS_REL).exists());
        assert!(home.join(RECEIPTS_REL).join(format!("{}.json", r.receipt_id)).exists());
        assert_eq!(r.policy_id, "host_housekeep.v1");
    }

    #[test]
    fn load_default_config_persists() {
        let dir = tempdir().unwrap();
        let c = load_or_init_config(dir.path());
        assert!(c.enabled);
        assert!(dir.path().join(CONFIG_REL).exists());
        let c2 = load_or_init_config(dir.path());
        assert_eq!(c.interval_secs, c2.interval_secs);
    }
}
