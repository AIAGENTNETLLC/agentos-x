//! gocryptfs 加密 vault 包装（办公套件静态加密）。
//!
//! # 概念
//! - **cipher_dir**：gocryptfs 密文目录（持久存储，含 `gocryptfs.conf`）。
//! - **mount_dir**：FUSE 挂载点（解密视图，进程生命周期内可读写明文）。
//!
//! # 口令规约
//! `data_key`（32 字节）由 [`crate::derive_office_data_key`] 从 machine_secret + license_id 派生，
//! 作为 gocryptfs 口令的 base64 编码（44 字符 BASE64_NOPAD 大写），写入进程 stdin。
//! gocryptfs init 需写两次（确认），mount 写一次。
//!
//! # Drop 语义
//! [`MountedVault`] 在 Drop 时调 `fusermount3 -u <mount_dir>` 卸载 FUSE，
//! postgres 进程必须在 vault drop 之前 Drop（否则 FUSE 忙碌无法卸载）。

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::io::Write;

use data_encoding::BASE64;

// ─── 口令辅助 ────────────────────────────────────────────────────────────────

/// data_key → gocryptfs 口令字符串（base64 编码 32 字节·44 字符·STANDARD_NO_PAD 大写）。
///
/// 此函数是纯逻辑转换，有独立单测。
pub fn data_key_to_passphrase(data_key: &[u8; 32]) -> String {
    BASE64.encode(data_key)
}

// ─── MountedVault ────────────────────────────────────────────────────────────

/// 已挂载的 vault 句柄。Drop 时 fusermount3 -u 卸载。
///
/// **必须持有到进程退出**（或在 EmbeddedPgHandle Drop 之后）——
/// postgres 访问 FUSE 文件系统期间不能卸载，否则 PG 崩溃。
pub struct MountedVault {
    pub mount_dir: PathBuf,
    mounted: bool,
}

impl std::fmt::Debug for MountedVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MountedVault")
            .field("mount_dir", &self.mount_dir)
            .field("mounted", &self.mounted)
            .finish()
    }
}

impl MountedVault {
    /// 构造（内部用）。
    fn new(mount_dir: PathBuf) -> Self {
        Self { mount_dir, mounted: true }
    }

    /// 主动卸载（Drop 也会调）。幂等。
    pub fn unmount(&mut self) {
        if !self.mounted {
            return;
        }
        let result = Command::new("fusermount3")
            .args(["-u", &self.mount_dir.to_string_lossy()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        match result {
            Ok(s) if s.success() => {
                tracing::info!("[office-vault] unmounted {}", self.mount_dir.display());
            }
            other => {
                tracing::warn!(
                    "[office-vault] fusermount3 -u {} failed: {:?}",
                    self.mount_dir.display(),
                    other
                );
            }
        }
        self.mounted = false;
    }
}

impl Drop for MountedVault {
    fn drop(&mut self) {
        self.unmount();
    }
}

// ─── EncryptedVault ──────────────────────────────────────────────────────────

/// gocryptfs 加密 vault 配置（cipher_dir + mount_dir 的封装）。
///
/// 不持有状态，只描述路径；实际挂载由 [`init_and_mount`](Self::init_and_mount) 执行。
#[derive(Debug, Clone)]
pub struct EncryptedVault {
    pub cipher_dir: PathBuf,
    pub mount_dir: PathBuf,
}

impl EncryptedVault {
    /// 构造 vault 配置描述符（不执行任何 I/O）。
    pub fn new(cipher_dir: impl Into<PathBuf>, mount_dir: impl Into<PathBuf>) -> Self {
        Self {
            cipher_dir: cipher_dir.into(),
            mount_dir: mount_dir.into(),
        }
    }

    /// 初始化（若未 init）并挂载 vault。
    ///
    /// # 流程
    /// 1. `mkdir -p cipher_dir mount_dir`。
    /// 2. 若 `cipher_dir/gocryptfs.conf` 不存在 → `gocryptfs -init` 写两遍口令。
    /// 3. `gocryptfs <cipher_dir> <mount_dir>` 写一遍口令，挂载。
    /// 4. 返回 [`MountedVault`]（Drop 时 fusermount3 -u）。
    pub fn init_and_mount(&self, data_key: &[u8; 32]) -> std::io::Result<MountedVault> {
        let passphrase = data_key_to_passphrase(data_key);

        // mkdir -p
        std::fs::create_dir_all(&self.cipher_dir)?;
        std::fs::create_dir_all(&self.mount_dir)?;

        // 若未 init → gocryptfs -init
        let conf = self.cipher_dir.join("gocryptfs.conf");
        if !conf.exists() {
            tracing::info!(
                "[office-vault] initializing gocryptfs vault at {}",
                self.cipher_dir.display()
            );
            let mut child = Command::new("gocryptfs")
                .args(["-init", self.cipher_dir.to_str().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "cipher_dir 含非 UTF-8")
                })?])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| {
                    std::io::Error::new(
                        e.kind(),
                        format!("gocryptfs -init spawn failed: {e}"),
                    )
                })?;

            // gocryptfs -init 要求两次口令（Enter Password + Repeat）
            if let Some(mut stdin) = child.stdin.take() {
                writeln!(stdin, "{passphrase}")?;
                writeln!(stdin, "{passphrase}")?;
            }

            let status = child.wait()?;
            if !status.success() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    format!("gocryptfs -init failed with exit code: {status}"),
                ));
            }
            tracing::info!("[office-vault] gocryptfs vault initialized");
        } else {
            tracing::info!("[office-vault] gocryptfs.conf exists, skipping init");
        }

        // gocryptfs <cipher_dir> <mount_dir>，口令写 stdin 一次
        tracing::info!(
            "[office-vault] mounting {} -> {}",
            self.cipher_dir.display(),
            self.mount_dir.display()
        );
        let mut child = Command::new("gocryptfs")
            .args([
                self.cipher_dir.to_str().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "cipher_dir 含非 UTF-8")
                })?,
                self.mount_dir.to_str().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "mount_dir 含非 UTF-8")
                })?,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                std::io::Error::new(e.kind(), format!("gocryptfs mount spawn failed: {e}"))
            })?;

        if let Some(mut stdin) = child.stdin.take() {
            writeln!(stdin, "{passphrase}")?;
        }

        let status = child.wait()?;
        if !status.success() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                format!(
                    "gocryptfs mount failed with exit code: {status} \
                     (wrong passphrase, or cipher_dir not initialized)"
                ),
            ));
        }

        tracing::info!(
            "[office-vault] mounted at {}",
            self.mount_dir.display()
        );
        Ok(MountedVault::new(self.mount_dir.clone()))
    }

    /// License 轮换：旧 data_key → 新 data_key 重包裹内部主密钥（gocryptfs -passwd）。
    ///
    /// **不重新加密数据**（gocryptfs 只改 master key 的包裹层）。
    /// 完成后旧 key 不再能挂载；新 key 可挂载。
    ///
    /// # 用法
    /// 调用此函数不影响当前已挂载的 vault（已挂载的进程仍可继续使用）。
    /// 典型流程：检测到 license 续签（license_id 不变但 machine_secret 更新）→
    /// 先 rotate_password，再重启后用新 key 挂载。
    pub fn rotate_password(
        &self,
        old_key: &[u8; 32],
        new_key: &[u8; 32],
    ) -> std::io::Result<()> {
        let old_pass = data_key_to_passphrase(old_key);
        let new_pass = data_key_to_passphrase(new_key);

        tracing::info!(
            "[office-vault] rotating password for vault at {}",
            self.cipher_dir.display()
        );

        // gocryptfs -passwd <cipher_dir>
        // 协议：stdin = old_pass\nnew_pass\nnew_pass\n
        let mut child = Command::new("gocryptfs")
            .args([
                "-passwd",
                self.cipher_dir.to_str().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "cipher_dir 含非 UTF-8")
                })?,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                std::io::Error::new(e.kind(), format!("gocryptfs -passwd spawn failed: {e}"))
            })?;

        if let Some(mut stdin) = child.stdin.take() {
            writeln!(stdin, "{old_pass}")?;
            writeln!(stdin, "{new_pass}")?;
            writeln!(stdin, "{new_pass}")?;
        }

        let status = child.wait()?;
        if !status.success() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                format!("gocryptfs -passwd failed: {status}"),
            ));
        }

        tracing::info!("[office-vault] password rotated successfully");
        Ok(())
    }
}

// ─── 测试 ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    // ─── 纯逻辑单测（无 gocryptfs 依赖）──────────────────────────────────────

    #[test]
    fn data_key_to_passphrase_deterministic() {
        let key = [0x42u8; 32];
        let p1 = data_key_to_passphrase(&key);
        let p2 = data_key_to_passphrase(&key);
        assert_eq!(p1, p2, "同 key 必须产生相同口令");
        // BASE64 编码 32 字节 = 44 字符（含 padding）
        assert_eq!(p1.len(), 44, "base64 编码 32 字节应为 44 字符");
    }

    #[test]
    fn data_key_to_passphrase_different_keys_differ() {
        let k1 = [0x01u8; 32];
        let k2 = [0x02u8; 32];
        assert_ne!(
            data_key_to_passphrase(&k1),
            data_key_to_passphrase(&k2),
            "不同 key 必须产生不同口令"
        );
    }

    #[test]
    fn data_key_passphrase_is_valid_base64() {
        let key = [0xABu8; 32];
        let passphrase = data_key_to_passphrase(&key);
        // 能解码回 32 字节
        let decoded = BASE64.decode(passphrase.as_bytes()).expect("必须是合法 base64");
        assert_eq!(decoded.len(), 32);
        // 解码后与原始 key 一致
        let orig: [u8; 32] = decoded.try_into().unwrap();
        assert_eq!(orig, key);
    }

    // ─── gocryptfs 集成测试（gated）───────────────────────────────────────────

    /// 检测 gocryptfs 是否在 PATH 中。
    fn gocryptfs_available() -> bool {
        Command::new("which")
            .arg("gocryptfs")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn make_test_dirs(tag: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("office-vault-test-{tag}-{}", std::process::id()));
        let cipher = base.join("cipher");
        let mount = base.join("mount");
        (cipher, mount)
    }

    /// init_and_mount → 写文件 → unmount(drop) → cipher_dir 里看不到明文
    /// → 重挂 → 能读回明文 → 错 key 挂载失败。
    #[test]
    fn vault_init_mount_unmount_remount_wrong_key() {
        if !gocryptfs_available() {
            eprintln!("[vault_test] gocryptfs not in PATH — skipping integration test");
            return;
        }

        let (cipher, mount) = make_test_dirs("basic");
        let _ = std::fs::remove_dir_all(&cipher);
        let _ = std::fs::remove_dir_all(&mount);

        let key: [u8; 32] = [0x55u8; 32];
        let wrong_key: [u8; 32] = [0xAAu8; 32];
        let vault = EncryptedVault::new(cipher.clone(), mount.clone());

        // init + mount
        let mut mv = vault.init_and_mount(&key).expect("init_and_mount 应成功");

        // 在 mount_dir 写文件
        let plain_file = mount.join("secret.txt");
        std::fs::write(&plain_file, b"hello encrypted world").expect("写文件应成功");

        // unmount（Drop）
        mv.unmount();

        // cipher_dir 里没有明文（文件名和内容都是密文）
        // 只检查明文文件名不出现在 cipher_dir
        let cipher_contents: Vec<String> = std::fs::read_dir(&cipher)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            !cipher_contents.contains(&"secret.txt".to_string()),
            "cipher_dir 不应出现明文文件名 secret.txt，实际: {:?}",
            cipher_contents
        );

        // 重挂 → 能读回明文
        let mv2 = vault.init_and_mount(&key).expect("同 key 重挂应成功");
        let content = std::fs::read(&plain_file).expect("重挂后应能读文件");
        assert_eq!(content, b"hello encrypted world", "重挂后内容应一致");
        drop(mv2);

        // 错 key → 挂载失败
        let result = vault.init_and_mount(&wrong_key);
        assert!(result.is_err(), "错 key 挂载应失败，实际: {:?}", result);

        // 清理
        let _ = std::fs::remove_dir_all(cipher.parent().unwrap());
    }

    /// rotate_password：旧 key 轮换为新 key → 旧 key 挂载失败，新 key 成功。
    #[test]
    fn vault_rotate_password() {
        if !gocryptfs_available() {
            eprintln!("[vault_rotate_test] gocryptfs not in PATH — skipping integration test");
            return;
        }

        let (cipher, mount) = make_test_dirs("rotate");
        let _ = std::fs::remove_dir_all(&cipher);
        let _ = std::fs::remove_dir_all(&mount);

        let old_key: [u8; 32] = [0x11u8; 32];
        let new_key: [u8; 32] = [0x22u8; 32];
        let vault = EncryptedVault::new(cipher.clone(), mount.clone());

        // init + mount with old_key
        let mv = vault.init_and_mount(&old_key).expect("init_and_mount with old_key 应成功");
        // 写一条数据
        std::fs::write(mount.join("data.txt"), b"rotatable data").expect("写文件");
        drop(mv);

        // rotate_password：old → new
        vault
            .rotate_password(&old_key, &new_key)
            .expect("rotate_password 应成功");

        // 旧 key 挂载失败
        let r_old = vault.init_and_mount(&old_key);
        assert!(r_old.is_err(), "轮换后旧 key 挂载应失败");

        // 新 key 挂载成功，数据完整
        let mv_new = vault.init_and_mount(&new_key).expect("轮换后新 key 挂载应成功");
        let content = std::fs::read(mount.join("data.txt")).expect("读文件");
        assert_eq!(content, b"rotatable data");
        drop(mv_new);

        // 清理
        let _ = std::fs::remove_dir_all(cipher.parent().unwrap());
    }
}
