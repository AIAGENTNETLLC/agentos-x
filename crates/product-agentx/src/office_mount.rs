//! 办公套件挂载（任务 ②·daemon 启动编排拉起 office-suite-api·标就绪）。
//!
//! daemon 启动时把本地办公套件 API（`office-suite-api` 二进制·绑 127.0.0.1·连内置 PG）作为
//! 受管子进程拉起，并探活 `/health` 标「办公套件就绪」。范式对齐 pg_embedded 的子进程句柄 +
//! Drop 优雅终止：办公套件随 daemon 生命周期起停。
//!
//! # 边界与诚实标记
//! - office-suite-api 是**独立编译的二进制**（apps/office-suite-api），daemon 以子进程方式协调
//!   （非 in-process：避免把 axum server 端口绑进 daemon 进程·便于独立崩溃隔离 / OTA 替换）。
//! - 二进制路径解析顺序：`OFFICE_SUITE_API_BIN` env → daemon 同目录 `office-suite-api` →
//!   `/usr/local/bin/office-suite-api`（ISO 镜像默认装入位）。找不到 → 诚实返
//!   `BinaryNotFound`（不假装就绪）。
//! - 内置 PG 连接：office-suite-api 自身读 `OFFICE_SUITE_API_*` / PG 连接 env（与 pg_embedded
//!   同一内置 PG 的 office schema）；本模块只负责拉起 + 探活 + 注入 bind addr，不替它配 PG。
//! - **真启 / 真探活需 daemon 进程内真有该二进制 + 内置 PG**（worktree 仅短链 cargo check）：
//!   readiness 探活是真 HTTP GET /health，未起 / 未就绪如实返回错误，不写假就绪。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

/// office-suite-api 默认本地 bind（与 apps/office-suite-api 默认一致）。
pub const OFFICE_SUITE_API_DEFAULT_BIND: &str = "127.0.0.1:18090";

/// ISO 镜像默认装入位（build-iso 把 office-suite-api 烤到这里）。
const OFFICE_SUITE_API_INSTALLED_PATH: &str = "/usr/local/bin/office-suite-api";

#[derive(Debug, thiserror::Error)]
pub enum OfficeMountError {
    #[error("office-suite-api 二进制未找到（查 OFFICE_SUITE_API_BIN / daemon 同目录 / {0}）")]
    BinaryNotFound(String),
    #[error("office-suite-api 拉起失败: {0}")]
    SpawnFailed(String),
    #[error("office-suite-api 未在 {0}s 内就绪（/health 探活失败）: {1}")]
    ReadinessTimeout(u64, String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// 办公套件挂载受管句柄：持有子进程，Drop 时优雅终止（随 daemon 起停）。
#[derive(Debug)]
pub struct OfficeSuiteMount {
    bind_addr: String,
    child: Mutex<Option<Child>>,
}

impl OfficeSuiteMount {
    /// agent 调用办公能力的 base url（http://<bind>）。
    pub fn base_url(&self) -> String {
        format!("http://{}", self.bind_addr)
    }

    /// 解析 office-suite-api 二进制路径（env → daemon 同目录 → ISO 默认装入位）。
    fn resolve_binary() -> Result<PathBuf, OfficeMountError> {
        if let Ok(p) = std::env::var("OFFICE_SUITE_API_BIN") {
            let path = PathBuf::from(p);
            if path.is_file() {
                return Ok(path);
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let sibling = dir.join("office-suite-api");
                if sibling.is_file() {
                    return Ok(sibling);
                }
            }
        }
        let installed = PathBuf::from(OFFICE_SUITE_API_INSTALLED_PATH);
        if installed.is_file() {
            return Ok(installed);
        }
        Err(OfficeMountError::BinaryNotFound(
            OFFICE_SUITE_API_INSTALLED_PATH.to_string(),
        ))
    }

    /// 读办公套件 bind addr（env 覆盖默认）。
    fn bind_addr_from_env() -> String {
        std::env::var("OFFICE_SUITE_API_BIND_ADDR")
            .unwrap_or_else(|_| OFFICE_SUITE_API_DEFAULT_BIND.to_string())
    }

    /// 拉起 office-suite-api 子进程并探活就绪（任务 ②）。
    ///
    /// `readiness_timeout_secs`：探活 /health 的最长等待秒数（轮询 200ms）。
    /// 成功返回受管句柄（Drop 时终止子进程）；二进制缺失 / 拉起失败 / 超时未就绪如实报错。
    pub async fn spawn_and_wait_ready(
        readiness_timeout_secs: u64,
    ) -> Result<Self, OfficeMountError> {
        let binary = Self::resolve_binary()?;
        let bind_addr = Self::bind_addr_from_env();

        let mut cmd = Command::new(&binary);
        cmd.env("OFFICE_SUITE_API_BIND_ADDR", &bind_addr)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Per-machine trust: ensure file exists, pass to child (never bake into ISO).
        if let Ok(t) = office_suite_core::ensure_local_trust_token_in_env() {
            if !t.is_empty() {
                cmd.env("OFFICE_LOCAL_TRUST_TOKEN", t);
            }
        }
        let child = cmd
            .spawn()
            .map_err(|e| OfficeMountError::SpawnFailed(format!("{}: {e}", binary.display())))?;

        let mount = Self {
            bind_addr: bind_addr.clone(),
            child: Mutex::new(Some(child)),
        };

        mount.wait_ready(readiness_timeout_secs).await?;
        Ok(mount)
    }

    /// 探活 /health 直到就绪或超时（轮询 200ms·真 HTTP GET）。
    async fn wait_ready(&self, timeout_secs: u64) -> Result<(), OfficeMountError> {
        let url = format!("{}/health", self.base_url());
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .no_proxy()
            .build()
            .map_err(|e| OfficeMountError::ReadinessTimeout(timeout_secs, format!("http client: {e}")))?;
        let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
        let mut last_err = String::from("尚未探活");
        while std::time::Instant::now() < deadline {
            match client.get(&url).send().await {
                Ok(resp) if resp.status().is_success() => return Ok(()),
                Ok(resp) => last_err = format!("HTTP {}", resp.status()),
                Err(e) => last_err = e.to_string(),
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        Err(OfficeMountError::ReadinessTimeout(timeout_secs, last_err))
    }

    /// 写一份办公套件就绪回执（agent 自知 + 审计·写到 storage 下 office_suite/ready.json）。
    pub fn write_ready_receipt(&self, storage_path: &Path) -> Result<(), OfficeMountError> {
        let dir = storage_path.join("office_suite");
        std::fs::create_dir_all(&dir)?;
        let receipt = serde_json::json!({
            "status": "ready",
            "service": "office-suite-api",
            "base_url": self.base_url(),
            "ready_at": chrono::Utc::now().to_rfc3339(),
        });
        std::fs::write(
            dir.join("ready.json"),
            serde_json::to_string_pretty(&receipt).unwrap_or_default(),
        )?;
        Ok(())
    }
}

impl Drop for OfficeSuiteMount {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.kill();
                let _ = child.wait();
                tracing::info!("[office-mount] office-suite-api 子进程已终止");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_not_found_is_honest() {
        // 清掉 env·确保不误命中真二进制（本机短链 check 环境无 office-suite-api 安装）。
        std::env::remove_var("OFFICE_SUITE_API_BIN");
        // 注：current_exe 同目录 / /usr/local/bin 可能恰好不存在该二进制 → 应得 BinaryNotFound。
        // 若 CI 环境恰好有同名二进制，此断言放宽为「解析出的是个文件」。
        match OfficeSuiteMount::resolve_binary() {
            Err(OfficeMountError::BinaryNotFound(_)) => {}
            Ok(p) => assert!(p.is_file(), "若解析成功必须是真实文件: {}", p.display()),
            Err(other) => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn bind_addr_default_and_override() {
        std::env::remove_var("OFFICE_SUITE_API_BIND_ADDR");
        assert_eq!(
            OfficeSuiteMount::bind_addr_from_env(),
            OFFICE_SUITE_API_DEFAULT_BIND
        );
        std::env::set_var("OFFICE_SUITE_API_BIND_ADDR", "127.0.0.1:19999");
        assert_eq!(OfficeSuiteMount::bind_addr_from_env(), "127.0.0.1:19999");
        std::env::remove_var("OFFICE_SUITE_API_BIND_ADDR");
    }
}
