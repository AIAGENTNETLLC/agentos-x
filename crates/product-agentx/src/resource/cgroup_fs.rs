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
    /// `memory.oom.group`：1 = 整组可被 OOM 连带。
    fn write_oom_group(&self, tier: &str, enabled: bool) -> Result<(), String>;
    /// 将 pid 写入 tier 的 `cgroup.procs`（P1 归层执行）。
    fn attach_process(&self, tier: &str, pid: u32) -> Result<(), String>;
    /// 列出某 tier cgroup 内 pid（OOM 选杀用）。
    fn list_tier_pids(&self, tier: &str) -> Vec<u32>;
    /// 写 `/proc/<pid>/oom_score_adj`（-1000..=1000）。
    fn set_oom_score_adj(&self, pid: u32, score: i32) -> Result<(), String>;
    /// 发信号：15=SIGTERM · 9=SIGKILL。
    fn signal_process(&self, pid: u32, signal: i32) -> Result<(), String>;
    fn read_knob(&self, tier: &str, knob: &str) -> Option<String>;
    fn list_processes(&self) -> Vec<ProcessInfo>;
    fn total_ram_bytes(&self) -> u64;
    /// fdinfo GPU engine lines aggregated per pid (raw usec-like counters).
    fn scan_gpu_fdinfo(&self) -> BTreeMap<u32, u64>;
    /// Soft fairness：落盘 frame-drop 请求（合成器/测试可读），非纯 log。
    fn request_frame_drop(&self, pid: u32, reason: &str) -> Result<(), String>;
    /// 最近 frame-drop 请求（测试用；Live 可返回空）。
    fn frame_drop_log(&self) -> Vec<(u32, String)> {
        Vec::new()
    }
}

/// 生产：读 `/proc/pressure` 与 `/sys/fs/cgroup/agentos.slice/...`（缺则 no-op 写）。
pub struct LiveCgroupBackend {
    cgroup_root: PathBuf,
    /// GPU frame-drop 请求落盘目录（AGENTX_HOME/evidence 由上层传 path 时写文件；此处用 /run）。
    frame_drop_dir: PathBuf,
}

impl LiveCgroupBackend {
    pub fn new() -> Self {
        Self {
            cgroup_root: PathBuf::from("/sys/fs/cgroup"),
            frame_drop_dir: PathBuf::from("/run/agentx/resource"),
        }
    }

    pub fn with_frame_drop_dir(mut self, dir: PathBuf) -> Self {
        self.frame_drop_dir = dir;
        self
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

    fn write_oom_group(&self, tier: &str, enabled: bool) -> Result<(), String> {
        let p = self.tier_path(tier).join("memory.oom.group");
        if !p.exists() {
            return Ok(());
        }
        let v = if enabled { "1" } else { "0" };
        std::fs::write(&p, v).map_err(|e| format!("write {}: {e}", p.display()))
    }

    fn attach_process(&self, tier: &str, pid: u32) -> Result<(), String> {
        if pid == 0 {
            return Ok(());
        }
        let p = self.tier_path(tier).join("cgroup.procs");
        if !p.exists() {
            return Err(format!("cgroup missing: {}", p.display()));
        }
        std::fs::write(&p, pid.to_string()).map_err(|e| format!("attach {pid}→{tier}: {e}"))
    }

    fn list_tier_pids(&self, tier: &str) -> Vec<u32> {
        let p = self.tier_path(tier).join("cgroup.procs");
        Self::read_file(&p)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect()
    }

    fn set_oom_score_adj(&self, pid: u32, score: i32) -> Result<(), String> {
        if pid == 0 {
            return Ok(());
        }
        let clamped = score.clamp(-1000, 1000);
        let p = PathBuf::from(format!("/proc/{pid}/oom_score_adj"));
        std::fs::write(&p, clamped.to_string()).map_err(|e| format!("oom_score_adj {pid}: {e}"))
    }

    fn signal_process(&self, pid: u32, signal: i32) -> Result<(), String> {
        if pid == 0 || pid == std::process::id() {
            return Err("refuse signal self/zero".into());
        }
        // libc kill
        let rc = unsafe { libc::kill(pid as i32, signal) };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!("kill({pid},{signal}) errno"))
        }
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
        // 真实 side-channel：落盘 JSON 行供合成器/测试消费（非 log-only）。
        let _ = std::fs::create_dir_all(&self.frame_drop_dir);
        let path = self.frame_drop_dir.join("frame_drop_requests.jsonl");
        let line = format!(
            "{{\"ts\":\"{}\",\"pid\":{pid},\"reason\":{}}}\n",
            chrono::Utc::now().to_rfc3339(),
            serde_json::to_string(reason).unwrap_or_else(|_| "\"\"".into())
        );
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("frame_drop file: {e}"))?;
        f.write_all(line.as_bytes())
            .map_err(|e| format!("frame_drop write: {e}"))?;
        tracing::info!(target: "resource.gpu", pid, reason, path=%path.display(), "request_frame_drop");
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
    /// tier → pids in cgroup.procs
    pub tier_procs: Mutex<BTreeMap<String, Vec<u32>>>,
    /// pid → oom_score_adj
    pub oom_adj: Mutex<BTreeMap<u32, i32>>,
    /// (pid, signal) kills issued
    pub signals: Mutex<Vec<(u32, i32)>>,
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
            tier_procs: Mutex::new(BTreeMap::new()),
            oom_adj: Mutex::new(BTreeMap::new()),
            signals: Mutex::new(vec![]),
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

    fn write_oom_group(&self, tier: &str, enabled: bool) -> Result<(), String> {
        self.knobs
            .lock()
            .map_err(|e| e.to_string())?
            .insert(
                Self::key(tier, "memory.oom.group"),
                if enabled { "1" } else { "0" }.into(),
            );
        Ok(())
    }

    fn attach_process(&self, tier: &str, pid: u32) -> Result<(), String> {
        if pid == 0 {
            return Ok(());
        }
        let mut map = self.tier_procs.lock().map_err(|e| e.to_string())?;
        // remove from other tiers first
        for (_t, pids) in map.iter_mut() {
            pids.retain(|p| *p != pid);
        }
        map.entry(tier.to_string()).or_default().push(pid);
        Ok(())
    }

    fn list_tier_pids(&self, tier: &str) -> Vec<u32> {
        self.tier_procs
            .lock()
            .ok()
            .and_then(|m| m.get(tier).cloned())
            .unwrap_or_default()
    }

    fn set_oom_score_adj(&self, pid: u32, score: i32) -> Result<(), String> {
        self.oom_adj
            .lock()
            .map_err(|e| e.to_string())?
            .insert(pid, score.clamp(-1000, 1000));
        Ok(())
    }

    fn signal_process(&self, pid: u32, signal: i32) -> Result<(), String> {
        self.signals
            .lock()
            .map_err(|e| e.to_string())?
            .push((pid, signal));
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

    fn frame_drop_log(&self) -> Vec<(u32, String)> {
        self.frame_drops.lock().map(|v| v.clone()).unwrap_or_default()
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
