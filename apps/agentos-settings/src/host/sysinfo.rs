//! System identity & hardware probes for the Overview page (shipped).
//! Pure parsers are unit-tested; live reads hit /proc, /sys and df.

use super::common::{run_cmd_loose, HostError};

// M2: PartialEq for poll diff-render (equal probe → no cache write → no repaint).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SysInfo {
    pub cpu_model: String,
    pub cpu_cores: String,
    pub mem_total: String,
    pub disk_total: String,
    pub gpu_model: String,
}

/// /proc/cpuinfo → first "model name" value + logical core count (pure).
pub fn parse_cpuinfo(body: &str) -> (Option<String>, usize) {
    let mut model = None;
    let mut cores = 0usize;
    for line in body.lines() {
        if line.starts_with("processor") {
            cores += 1;
        }
        if model.is_none() {
            if let Some(v) = line.split_once(':') {
                if v.0.trim() == "model name" {
                    let m = v.1.trim();
                    if !m.is_empty() {
                        model = Some(m.to_string());
                    }
                }
            }
        }
    }
    (model, cores)
}

/// /proc/meminfo → MemTotal in KiB (pure).
pub fn parse_meminfo_total_kb(body: &str) -> Option<u64> {
    for line in body.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            return rest
                .trim()
                .trim_end_matches("kB")
                .trim()
                .parse::<u64>()
                .ok();
        }
    }
    None
}

/// `df -B1 /` → total bytes of the root filesystem (pure).
pub fn parse_df_total_bytes(body: &str) -> Option<u64> {
    // header line + data line; data: filesystem 1B-blocks Used Available Use% Mounted
    let line = body.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    cols.get(1)?.parse::<u64>().ok()
}

/// lspci output → first VGA/3D controller description, bus id stripped (pure).
pub fn parse_lspci_gpu(body: &str) -> Option<String> {
    for line in body.lines() {
        let low = line.to_ascii_lowercase();
        if low.contains("vga compatible controller") || low.contains("3d controller") {
            if let Some((_, desc)) = line.split_once(": ") {
                let d = desc.trim();
                if !d.is_empty() {
                    return Some(d.to_string());
                }
            }
        }
    }
    None
}

/// Human-readable GiB from KiB (pure).
pub fn fmt_gib_from_kib(kib: u64) -> String {
    format!("{:.0} GiB", kib as f64 / 1024.0 / 1024.0)
}

/// Human-readable GB from bytes (pure).
pub fn fmt_gb_from_bytes(b: u64) -> String {
    format!("{:.0} GB", b as f64 / 1_000_000_000.0)
}

/// Live probe. Every field is best-effort — a missing tool never fails the page.
pub fn probe_sysinfo() -> Result<SysInfo, HostError> {
    let mut info = SysInfo::default();

    if let Ok(cpuinfo) = std::fs::read_to_string("/proc/cpuinfo") {
        let (model, cores) = parse_cpuinfo(&cpuinfo);
        info.cpu_model = model.unwrap_or_default();
        if cores > 0 {
            info.cpu_cores = cores.to_string();
        }
    }
    if let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo") {
        if let Some(kib) = parse_meminfo_total_kb(&meminfo) {
            info.mem_total = fmt_gib_from_kib(kib);
        }
    }
    if let Ok((_, out, _)) = run_cmd_loose("df", &["-B1", "/"]) {
        if let Some(b) = parse_df_total_bytes(&out) {
            info.disk_total = fmt_gb_from_bytes(b);
        }
    }
    if let Ok((_, out, _)) = run_cmd_loose("lspci", &[]) {
        info.gpu_model = parse_lspci_gpu(&out).unwrap_or_default();
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpuinfo_model_and_cores() {
        let body = "processor\t: 0\nmodel name\t: Intel(R) Core(TM) i7-12700\n\nprocessor\t: 1\nmodel name\t: Intel(R) Core(TM) i7-12700\n";
        let (m, c) = parse_cpuinfo(body);
        assert_eq!(m.as_deref(), Some("Intel(R) Core(TM) i7-12700"));
        assert_eq!(c, 2);
    }

    #[test]
    fn cpuinfo_missing_model_honest() {
        let (m, c) = parse_cpuinfo("processor\t: 0\nbogomips\t: 100\n");
        assert_eq!(m, None);
        assert_eq!(c, 1);
    }

    #[test]
    fn meminfo_total() {
        assert_eq!(
            parse_meminfo_total_kb("MemTotal:       16384000 kB\nMemFree: 1 kB\n"),
            Some(16_384_000)
        );
        assert_eq!(parse_meminfo_total_kb("Buffers: 1 kB\n"), None);
    }

    #[test]
    fn df_total() {
        let body = "Filesystem     1B-blocks        Used   Available Use% Mounted on\n/dev/sda1      512110190592 100000000 400000000000  20% /\n";
        assert_eq!(parse_df_total_bytes(body), Some(512_110_190_592));
    }

    #[test]
    fn lspci_gpu_first_vga() {
        let body = "00:02.0 VGA compatible controller: Intel Corporation UHD Graphics 770 (rev 0c)\n01:00.0 USB controller: X\n";
        assert_eq!(
            parse_lspci_gpu(body).as_deref(),
            Some("Intel Corporation UHD Graphics 770 (rev 0c)")
        );
        assert_eq!(parse_lspci_gpu("01:00.0 USB controller: X\n"), None);
    }

    #[test]
    fn fmt_units() {
        assert_eq!(fmt_gib_from_kib(16_384_000), "16 GiB");
        assert_eq!(fmt_gb_from_bytes(512_110_190_592), "512 GB");
    }
}
