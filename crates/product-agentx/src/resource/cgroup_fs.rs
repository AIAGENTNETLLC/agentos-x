//! cgroup / PSI / 进程列表薄适配层（可注入假后端供单测）。

use crate::resource::classify::ProcessInfo;
use crate::resource::telemetry::{
    parse_cpu_stat_usage_usec, parse_memory_events_oom_kill, parse_psi_file, PsiSnapshot,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub trait CgroupBackend: Send + Sync {
    fn read_psi(&self) -> PsiSnapshot;
    fn read_cpu_usage_usec(&self, tier: &str) -> Option<u64>;
    fn read_memory_current(&self, tier: &str) -> Option<u64>;
    fn read_memory_oom_kill(&self, tier: &str) -> Option<u64>;
    fn write_cpu_weight(&self, tier: &str, weight: u64) -> Result<(), String>;
    fn write_cpu_max(&self, tier: &str, max_pct: Option<u32>) -> Result<(), String>;
    fn write_memory_high(&self, tier: &str, bytes: u64) -> Result<(), String>;
    fn write_memory_max(&self, tier: &str, bytes: u64) -> Result<(), String>;
    fn write_swappiness(&self, tier: &str, value: u32) -> Result<(), String>;
    fn read_knob(&self, tier: &str, knob: &str) -> Option<String>;
    fn list_processes(&self) -> Vec<ProcessInfo>;
    fn total_ram_bytes(&self) -> u64;
    /// fdinfo GPU engine lines aggregated per pid (raw usec-like counters).
    fn scan_gpu_fdinfo(&self) -> BTreeMap<u32, u64>;
    /// Soft fairness: record request to drop frame rate for pid (mutter path or log).
    fn request_frame_drop(&self, pid: u32, reason: &str) -> Result<(), String>;
}

/// 生产：读 `/proc/pressure` 与 `/sys/fs/cgroup/agentos.slice/...`（缺则 no-op 写）。
pub struct LiveCgroupBackend {
    cgroup_root: PathBuf,
}

impl LiveCgroupBackend {
    pub fn new() -> Self {
        Self {
            cgroup_root: PathBuf::from("/sys/fs/cgroup"),
        }
    }

    fn tier_path(&self, tier: &str) -> PathBuf {
        // Prefer delegated agentos hierarchy if present
        let preferred = self
            .cgroup_root
            .join("agentos.slice")
            .join(format!("agentos-{tier}.slice"));
        if preferred.exists() {
            preferred
        } else {
            self.cgroup_root
                .join(format!("agentos-{tier}.slice"))
        }
    }

    fn read_file(path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
}

impl Default for LiveCgroupBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CgroupBackend for LiveCgroupBackend {
    fn read_psi(&self) -> PsiSnapshot {
        let cpu = Self::read_file(Path::new("/proc/pressure/cpu")).unwrap_or_default();
        let mem = Self::read_file(Path::new("/proc/pressure/memory")).unwrap_or_default();
        let io = Self::read_file(Path::new("/proc/pressure/io")).unwrap_or_default();
        let (cpu_some, cpu_full) = parse_psi_file(&cpu);
        let (mem_some, mem_full) = parse_psi_file(&mem);
        let (io_some, _) = parse_psi_file(&io);
        PsiSnapshot {
            cpu_some_avg10: cpu_some,
            cpu_full_avg10: cpu_full,
            mem_some_avg10: mem_some,
            mem_full_avg10: mem_full,
            io_some_avg10: io_some,
        }
    }

    fn read_cpu_usage_usec(&self, tier: &str) -> Option<u64> {
        let p = self.tier_path(tier).join("cpu.stat");
        parse_cpu_stat_usage_usec(&Self::read_file(&p)?)
    }

    fn read_memory_current(&self, tier: &str) -> Option<u64> {
        let p = self.tier_path(tier).join("memory.current");
        Self::read_file(&p)?.trim().parse().ok()
    }

    fn read_memory_oom_kill(&self, tier: &str) -> Option<u64> {
        let p = self.tier_path(tier).join("memory.events");
        parse_memory_events_oom_kill(&Self::read_file(&p)?)
    }

    fn write_cpu_weight(&self, tier: &str, weight: u64) -> Result<(), String> {
        let p = self.tier_path(tier).join("cpu.weight");
        std::fs::write(&p, weight.to_string()).map_err(|e| format!("write {}: {e}", p.display()))
    }

    fn write_cpu_max(&self, tier: &str, max_pct: Option<u32>) -> Result<(), String> {
        let p = self.tier_path(tier).join("cpu.max");
        let body = match max_pct {
            None => "max 100000".to_string(),
            Some(pct) => {
                let period = 100_000u64;
                let quota = period * u64::from(pct) / 100;
                format!("{quota} {period}")
            }
        };
        std::fs::write(&p, body).map_err(|e| format!("write {}: {e}", p.display()))
    }

    fn write_memory_high(&self, tier: &str, bytes: u64) -> Result<(), String> {
        let p = self.tier_path(tier).join("memory.high");
        std::fs::write(&p, bytes.to_string()).map_err(|e| format!("write {}: {e}", p.display()))
    }

    fn write_memory_max(&self, tier: &str, bytes: u64) -> Result<(), String> {
        let p = self.tier_path(tier).join("memory.max");
        std::fs::write(&p, bytes.to_string()).map_err(|e| format!("write {}: {e}", p.display()))
    }

    fn write_swappiness(&self, tier: &str, value: u32) -> Result<(), String> {
        let p = self.tier_path(tier).join("memory.swappiness");
        // not all kernels expose this; ignore missing
        if !p.exists() {
            return Ok(());
        }
        std::fs::write(&p, value.to_string()).map_err(|e| format!("write {}: {e}", p.display()))
    }

    fn read_knob(&self, tier: &str, knob: &str) -> Option<String> {
        Self::read_file(&self.tier_path(tier).join(knob)).map(|s| s.trim().to_string())
    }

    fn list_processes(&self) -> Vec<ProcessInfo> {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir("/proc") else {
            return out;
        };
        for ent in rd.flatten() {
            let name = ent.file_name();
            let s = name.to_string_lossy();
            if !s.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let pid: u32 = match s.parse() {
                Ok(p) => p,
                Err(_) => continue,
            };
            let cmdline = std::fs::read_to_string(ent.path().join("cmdline"))
                .unwrap_or_default()
                .replace('\0', " ");
            let comm = std::fs::read_to_string(ent.path().join("comm"))
                .unwrap_or_default()
                .trim()
                .to_string();
            out.push(ProcessInfo {
                pid,
                comm,
                cmdline,
                cgroup: String::new(),
            });
            if out.len() > 512 {
                break;
            }
        }
        out
    }

    fn total_ram_bytes(&self) -> u64 {
        if let Ok(s) = std::fs::read_to_string("/proc/meminfo") {
            for line in s.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    let kb: u64 = rest
                        .split_whitespace()
                        .next()
                        .and_then(|x| x.parse().ok())
                        .unwrap_or(0);
                    return kb * 1024;
                }
            }
        }
        8 * 1024 * 1024 * 1024
    }

    fn scan_gpu_fdinfo(&self) -> BTreeMap<u32, u64> {
        let mut map = BTreeMap::new();
        let Ok(rd) = std::fs::read_dir("/proc") else {
            return map;
        };
        for ent in rd.flatten() {
            let name = ent.file_name();
            let s = name.to_string_lossy();
            if !s.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let pid: u32 = match s.parse() {
                Ok(p) => p,
                Err(_) => continue,
            };
            let fdinfo = ent.path().join("fdinfo");
            let Ok(fds) = std::fs::read_dir(fdinfo) else {
                continue;
            };
            let mut total = 0u64;
            for fd in fds.flatten() {
                let Ok(body) = std::fs::read_to_string(fd.path()) else {
                    continue;
                };
                total = total.saturating_add(parse_drm_engine_total(&body));
            }
            if total > 0 {
                map.insert(pid, total);
            }
        }
        map
    }

    fn request_frame_drop(&self, pid: u32, reason: &str) -> Result<(), String> {
        // Best-effort: write evidence side-channel; mutter D-Bus is optional.
        tracing::info!(target: "resource.gpu", pid, reason, "request_frame_drop");
        Ok(())
    }
}

/// 解析 drm fdinfo 中 drm-engine-* / drm-cycles-* 累加。
pub fn parse_drm_engine_total(fdinfo: &str) -> u64 {
    let mut total = 0u64;
    for line in fdinfo.lines() {
        let line = line.trim();
        if line.starts_with("drm-engine-") || line.starts_with("drm-cycles-") {
            if let Some(v) = line.split_whitespace().nth(1) {
                if let Ok(n) = v.parse::<u64>() {
                    total = total.saturating_add(n);
                }
            }
        }
    }
    total
}

/// 测试用假 cgroupfs（内存 map）。
pub struct FakeCgroupBackend {
    pub psi_cpu_some_avg10: f64,
    pub psi_mem_some_avg10: f64,
    pub knobs: Mutex<BTreeMap<String, String>>,
    pub gpu: Mutex<BTreeMap<u32, u64>>,
    pub processes: Vec<ProcessInfo>,
    pub ram: u64,
    pub frame_drops: Mutex<Vec<(u32, String)>>,
}

impl FakeCgroupBackend {
    pub fn with_defaults() -> Self {
        Self {
            psi_cpu_some_avg10: 0.0,
            psi_mem_some_avg10: 0.0,
            knobs: Mutex::new(BTreeMap::new()),
            gpu: Mutex::new(BTreeMap::new()),
            processes: vec![],
            ram: 8 * 1024 * 1024 * 1024,
            frame_drops: Mutex::new(vec![]),
        }
    }

    fn key(tier: &str, knob: &str) -> String {
        format!("{tier}/{knob}")
    }
}

impl CgroupBackend for FakeCgroupBackend {
    fn read_psi(&self) -> PsiSnapshot {
        PsiSnapshot {
            cpu_some_avg10: Some(self.psi_cpu_some_avg10),
            cpu_full_avg10: Some(0.0),
            mem_some_avg10: Some(self.psi_mem_some_avg10),
            mem_full_avg10: Some(0.0),
            io_some_avg10: Some(0.0),
        }
    }

    fn read_cpu_usage_usec(&self, tier: &str) -> Option<u64> {
        self.knobs
            .lock()
            .ok()?
            .get(&Self::key(tier, "cpu.stat.usage"))
            .and_then(|s| s.parse().ok())
    }

    fn read_memory_current(&self, tier: &str) -> Option<u64> {
        self.knobs
            .lock()
            .ok()?
            .get(&Self::key(tier, "memory.current"))
            .and_then(|s| s.parse().ok())
    }

    fn read_memory_oom_kill(&self, tier: &str) -> Option<u64> {
        self.knobs
            .lock()
            .ok()?
            .get(&Self::key(tier, "memory.events.oom_kill"))
            .and_then(|s| s.parse().ok())
    }

    fn write_cpu_weight(&self, tier: &str, weight: u64) -> Result<(), String> {
        self.knobs
            .lock()
            .map_err(|e| e.to_string())?
            .insert(Self::key(tier, "cpu.weight"), weight.to_string());
        Ok(())
    }

    fn write_cpu_max(&self, tier: &str, max_pct: Option<u32>) -> Result<(), String> {
        let v = max_pct
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "max".into());
        self.knobs
            .lock()
            .map_err(|e| e.to_string())?
            .insert(Self::key(tier, "cpu.max"), v);
        Ok(())
    }

    fn write_memory_high(&self, tier: &str, bytes: u64) -> Result<(), String> {
        self.knobs
            .lock()
            .map_err(|e| e.to_string())?
            .insert(Self::key(tier, "memory.high"), bytes.to_string());
        Ok(())
    }

    fn write_memory_max(&self, tier: &str, bytes: u64) -> Result<(), String> {
        self.knobs
            .lock()
            .map_err(|e| e.to_string())?
            .insert(Self::key(tier, "memory.max"), bytes.to_string());
        Ok(())
    }

    fn write_swappiness(&self, tier: &str, value: u32) -> Result<(), String> {
        self.knobs
            .lock()
            .map_err(|e| e.to_string())?
            .insert(Self::key(tier, "memory.swappiness"), value.to_string());
        Ok(())
    }

    fn read_knob(&self, tier: &str, knob: &str) -> Option<String> {
        self.knobs.lock().ok()?.get(&Self::key(tier, knob)).cloned()
    }

    fn list_processes(&self) -> Vec<ProcessInfo> {
        self.processes.clone()
    }

    fn total_ram_bytes(&self) -> u64 {
        self.ram
    }

    fn scan_gpu_fdinfo(&self) -> BTreeMap<u32, u64> {
        self.gpu.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn request_frame_drop(&self, pid: u32, reason: &str) -> Result<(), String> {
        if let Ok(mut v) = self.frame_drops.lock() {
            v.push((pid, reason.to_string()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_drm_fdinfo_sample() {
        let s = "pos:\t0\ndrm-engine-render:\t1000\ndrm-cycles-render:\t50\n";
        assert_eq!(parse_drm_engine_total(s), 1050);
    }
}
