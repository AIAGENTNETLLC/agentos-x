//! browser_state：headless Chromium 单例进程管理器。
//!
//! # 为什么要单例
//! 每次工具调用都 spawn 新 Chromium 进程约需 500ms 启动时间，且内存开销大（约 100MB）。
//! 单例方案：首次调用时 lazy init，后续调用复用同一进程，tab 按需开关。
//! 进程崩溃时 BrowserGuard 检测到并在下次调用时自动重建。
//!
//! # 安全说明
//! - 必须传 `--no-sandbox`：ISO rootfs 内以 root 运行（单 operator OS，无多用户隔离），
//!   内核沙箱（seccomp/namespace）需要非 root 或 user namespace，root 下 sandbox 直接报错。
//! - `--disable-dev-shm-usage`：容器/虚机 /dev/shm 通常很小（64MB），Chrome 会 OOM crash；
//!   改用 /tmp 替代 shm，避免随机崩溃。
//! - `--disable-background-networking`：禁止 Chrome 后台自动联网（安全更新/GCM/DNS 预热），
//!   减少非 agent 发起的网络噪声，符合 AgentOS X 最小权限原则。

use std::env;
use std::path::PathBuf;
use std::sync::Arc;
// futures_util 是 futures-util 的 crate name（chromiumoxide 间接依赖·已在 Cargo.lock 中）
// 使用 StreamExt trait 让 Handler（实现 Stream）能调用 .next().await
use futures_util::StreamExt as _;
use tokio::sync::Mutex;

use chromiumoxide::browser::{Browser, BrowserConfig};
use chromiumoxide::page::Page;

/// headless Chromium 进程单例持有者。
/// 字段包在 Arc<Mutex<>> 内，使 BrowserState 可被 Clone 后跨 async 边界传递。
pub struct BrowserState {
    inner: Arc<Mutex<Option<BrowserInner>>>,
}

struct BrowserInner {
    browser: Browser,
    /// CDP 事件循环后台 task handle（必须保持存活，否则所有 CDP 命令 hang）
    _handler_task: tokio::task::JoinHandle<()>,
}

impl Default for BrowserState {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserState {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(None)),
        }
    }

    /// 取一个可用的 BrowserGuard（lazy init，进程崩溃后自动重建）。
    pub async fn get_or_init(&self) -> Result<BrowserGuard, String> {
        let mut guard = self.inner.lock().await;

        // 检测已有实例是否还活着（通过 handler_task 是否 finish 判断进程死亡）
        if let Some(inner) = guard.as_ref() {
            if !inner._handler_task.is_finished() {
                // 进程正常运行，直接返回 guard（引用 Arc，不拷贝 Browser）
                drop(guard);
                return Ok(BrowserGuard {
                    inner: Arc::clone(&self.inner),
                });
            }
            // handler_task 已完成 → Chromium 进程已退出，清掉重建
            tracing::warn!("browser_state: Chromium 进程已退出，自动重建单例");
            *guard = None;
        }

        // 首次 init 或崩溃后重建
        let binary = find_chromium_binary()?;
        tracing::info!("browser_state: 启动 headless Chromium → {}", binary.display());

        // new_headless_mode() 传 --headless=new（Chrome 112+ 新式 headless·更稳定）
        let config = BrowserConfig::builder()
            .chrome_executable(&binary)
            .new_headless_mode()
            // root 运行必须关内核沙箱（OS 层单 operator·安全靠 agent 权限控制）
            .arg("--no-sandbox")
            .arg("--disable-setuid-sandbox")
            // /dev/shm 在 squashfs live rootfs 通常只有 64MB，Chrome 会 OOM crash
            .arg("--disable-dev-shm-usage")
            // 禁止 Chrome 后台自动联网（安全更新/GCM/DNS 预热等），
            // 所有网络请求只来自 agent 明确发出的 CDP 导航命令
            .arg("--disable-background-networking")
            // 关后台标签节流，agent 批量操作多 tab 时不因 JS 暂停致 CDP 超时
            .arg("--disable-background-timer-throttling")
            .arg("--disable-renderer-backgrounding")
            // 跳过首次运行向导（不弹 Profile 选择 / 隐私协议对话框）
            .arg("--no-first-run")
            // 禁 zygote 进程（降内存/加速启动·headless 下 zygote 无收益）
            .arg("--no-zygote")
            // 让部分站点不检测到 Headless（减少反爬）
            .arg("--disable-blink-features=AutomationControlled")
            .build()
            .map_err(|e| format!("browser config 构建失败: {e}"))?;

        let (browser, mut handler) = Browser::launch(config)
            .await
            .map_err(|e| format!("Chromium 启动失败（确认 binary 路径和权限）: {e}"))?;

        // CDP 事件循环必须持续 poll（Handler 实现 Stream<Item=Result<()>>）。
        // 放入后台 task 驱动，不阻塞主线程。handler 退出即 Chromium 进程死亡。
        let handler_task = tokio::spawn(async move {
            while let Some(event) = handler.next().await {
                if let Err(e) = event {
                    tracing::debug!("browser_state: CDP handler event error: {e}");
                }
            }
            tracing::info!("browser_state: CDP handler 事件循环退出（Chromium 已关闭）");
        });

        *guard = Some(BrowserInner {
            browser,
            _handler_task: handler_task,
        });

        drop(guard);
        Ok(BrowserGuard {
            inner: Arc::clone(&self.inner),
        })
    }
}

/// BrowserGuard：临时访问 Browser 的句柄（持有 Arc 引用·不持有锁）。
/// 每次 new_page / pages 操作会短暂加锁，操作完释放，允许并发调用。
pub struct BrowserGuard {
    inner: Arc<Mutex<Option<BrowserInner>>>,
}

impl BrowserGuard {
    /// 开一个新标签页（导航到 about:blank 后再 goto 目标 URL）。
    pub async fn new_page(&self) -> Result<Page, String> {
        let guard = self.inner.lock().await;
        let inner = guard
            .as_ref()
            .ok_or("browser 实例不可用（已清空·请重新 get_or_init）")?;
        inner
            .browser
            .new_page("about:blank")
            .await
            .map_err(|e| format!("new_page 失败: {e}"))
    }

    /// 列出当前所有已打开的标签页。
    pub async fn pages(&self) -> Result<Vec<Page>, String> {
        let guard = self.inner.lock().await;
        let inner = guard
            .as_ref()
            .ok_or("browser 实例不可用")?;
        inner
            .browser
            .pages()
            .await
            .map_err(|e| format!("pages 查询失败: {e}"))
    }
}

/// 查找系统上可用的 headless Chromium binary。
/// 优先顺序（由确定到兜底）：
///   1. 环境变量 AGENTX_BROWSER_BINARY（ops 明确指定）
///   2. /opt/agentx/browsers 通配 playwright 烤入的 headless_shell
///   3. 系统 PATH 中的 chromium-browser / chromium / google-chrome-stable
fn find_chromium_binary() -> Result<PathBuf, String> {
    // 1. 显式 env 配置（精确路径·ops 烤 ISO 时可在 systemd unit 里设置）
    if let Ok(path) = env::var("AGENTX_BROWSER_BINARY") {
        let p = PathBuf::from(path.trim());
        if p.exists() {
            return Ok(p);
        }
        tracing::warn!(
            "browser_state: AGENTX_BROWSER_BINARY={} 路径不存在",
            p.display()
        );
    }

    // 2. playwright 烤入位置通配查找（优先 headless_shell，比完整 Chromium 小约 40%）
    // build-iso.sh [2b/9] 用 playwright install chromium-headless-shell 装到 /opt/agentx/browsers
    // playwright 目录结构：
    //   /opt/agentx/browsers/chromium-headless-shell-<build>/chrome-linux/headless_shell
    let playwright_bases = [
        "/opt/agentx/browsers",
    ];
    // playwright 各版本的 headless chromium 落点命名不一·按从新到旧依次匹配：
    //   最新（CfT·chromium_headless_shell-1228+）：
    //     chromium_headless_shell-<rev>/chrome-headless-shell-linux64/chrome-headless-shell
    //   playwright 1.50.1（下划线目录 + 老 chrome-linux 子路径·实测 chromium_headless_shell-1155）：
    //     chromium_headless_shell-<rev>/chrome-linux/headless_shell
    //   更旧（连字符目录）：chromium-headless-shell-<build>/chrome-linux/headless_shell
    //   完整 chromium 兜底：chromium-<build>/chrome-linux/chrome
    let glob_patterns = [
        "chromium_headless_shell-*/chrome-headless-shell-linux64/chrome-headless-shell",
        "chromium_headless_shell-*/chrome-linux/headless_shell",
        "chromium-headless-shell-*/chrome-linux/headless_shell",
        "chromium-*/chrome-linux/chrome",
    ];
    for base in &playwright_bases {
        for pat in &glob_patterns {
            if let Ok(entries) = glob::glob(&format!("{base}/{pat}")) {
                for entry in entries.flatten() {
                    if entry.exists() {
                        tracing::info!(
                            "browser_state: 找到 playwright chromium binary: {}",
                            entry.display()
                        );
                        return Ok(entry);
                    }
                }
            }
        }
    }

    // 3. 系统 PATH / 常见绝对路径（拒绝 Ubuntu chromium-browser snap 过渡 stub）
    // stub 特征：shell 脚本含 "requires the chromium snap" / "snap install chromium"
    let candidates: &[&str] = &[
        "google-chrome-stable",
        "google-chrome",
        "chromium",
        "chromium-browser",
        "/usr/bin/google-chrome-stable",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/snap/bin/chromium",
        "/usr/bin/chromium-browser",
    ];
    for name in candidates {
        let path = if name.starts_with('/') {
            PathBuf::from(name)
        } else if let Ok(output) = std::process::Command::new("which").arg(name).output() {
            if !output.status.success() {
                continue;
            }
            let path_str = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if path_str.is_empty() {
                continue;
            }
            PathBuf::from(path_str)
        } else {
            continue;
        };
        if is_usable_chromium_binary(&path) {
            tracing::info!(
                "browser_state: 使用系统 Chromium binary: {}",
                path.display()
            );
            return Ok(path);
        }
        tracing::warn!(
            "browser_state: 跳过无效/stub Chromium 路径: {}",
            path.display()
        );
    }

    Err(
        "找不到可用 headless Chromium（已拒绝 Ubuntu snap 过渡 stub）。\
        请：① 烤入 /opt/agentx/browsers 的 playwright chromium-headless-shell；\
        ② 或 `snap install chromium` / 安装 google-chrome-stable；\
        ③ 或设置 AGENTX_BROWSER_BINARY 指向真实 ELF。\
        若只需给人打开桌面浏览器，请用 desktop.open_browser（走 agentos-browser/epiphany）。"
            .to_string(),
    )
}

/// 拒绝 Ubuntu `/usr/bin/chromium-browser` snap 过渡脚本等假 binary。
/// 真 CDP 需要可执行 ELF 或可用 snap 入口，不能是「please snap install」的 sh 提示。
fn is_usable_chromium_binary(path: &std::path::Path) -> bool {
    if !path.exists() {
        return false;
    }
    // 读文件头：ELF 直接过；脚本则检查是否 snap stub
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    if bytes.len() >= 4 && &bytes[0..4] == b"\x7fELF" {
        return true;
    }
    // 可执行但非 ELF：检查 stub 文案
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    if head.contains("requires the chromium snap")
        || head.contains("snap install chromium")
        || head.contains("chromium snap")
    {
        return false;
    }
    // 其他 wrapper：要求 resolved 最终可 which 且非空路径
    path.is_file()
}
