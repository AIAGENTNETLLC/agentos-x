//! Resumable downloader with incremental sha256 verification.
//!
//! [`ResumableDownloader`] fetches a bundle from a URL to the local filesystem
//! with HTTP `Range`-based resume support. If a `.partial` file already exists
//! in the download directory, the downloader sends a `Range: bytes=N-` header
//! to resume from the byte offset where the previous attempt left off.
//!
//! After the stream completes, the final file is verified against
//! `expected_size` and `expected_sha256` before being atomically renamed to
//! its final filename.
//!
//! The download method is `async` to allow streaming I/O without blocking the
//! caller's thread. Progress is reported via the [`DownloadProgress`] trait.

use std::path::{Path, PathBuf};

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::channel::normalize_sha256;
use crate::error::{UpdateError, UpdateErrorCode};

/// Resumable HTTP downloader with size + sha256 verification.
pub struct ResumableDownloader {
    pub url: String,
    pub expected_sha256: String,
    pub expected_size: u64,
    pub download_dir: String,
    /// Minimum bytes between progress callbacks (granularity).
    pub chunk_size: usize,
}

/// Progress callback trait for download monitoring.
pub trait DownloadProgress: Send + Sync {
    /// Called periodically during download with cumulative bytes done / total.
    fn on_progress(&self, bytes_done: u64, bytes_total: u64);
    /// Called when the download is cancelled or interrupted.
    fn on_cancelled(&self);
}

/// Result of a successful download.
#[derive(Debug, Clone)]
pub struct DownloadResult {
    /// Final local path of the downloaded file.
    pub local_path: String,
    /// Total bytes downloaded (including resumed bytes if applicable).
    pub bytes_downloaded: u64,
    /// sha256 of the complete file (`sha256:<hex>` format).
    pub sha256: String,
    /// Whether the download was resumed from a partial file.
    pub resumed: bool,
}

impl ResumableDownloader {
    /// Create a new downloader with a 64 KiB progress granularity.
    pub fn new(
        url: impl Into<String>,
        expected_sha256: impl Into<String>,
        expected_size: u64,
        download_dir: impl Into<String>,
    ) -> Self {
        Self {
            url: url.into(),
            expected_sha256: expected_sha256.into(),
            expected_size,
            download_dir: download_dir.into(),
            chunk_size: 64 * 1024,
        }
    }

    /// Path of the `.partial` file (in-progress download).
    fn partial_path(&self) -> PathBuf {
        Path::new(&self.download_dir).join("download.partial")
    }

    /// Final destination path, derived from the URL's last path segment.
    fn final_path(&self) -> PathBuf {
        let path_part = self.url.split('?').next().unwrap_or(&self.url);
        let name = path_part
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("download.bin");
        Path::new(&self.download_dir).join(name)
    }

    /// Download the bundle with resume support, then verify size + sha256.
    ///
    /// Flow:
    /// 1. Ensure download directory exists.
    /// 2. Check for an existing `.partial` file; if present, send `Range` header.
    /// 3. Stream response body to `.partial` file (append if resuming).
    /// 4. Verify total size matches `expected_size` (keep partial on mismatch
    ///    for future resumption).
    /// 5. Rename `.partial` → final filename.
    /// 6. Compute sha256; if mismatch, delete the file and return
    ///    [`DownloadChecksumMismatch`](UpdateErrorCode::DownloadChecksumMismatch).
    pub async fn download(
        &self,
        progress: &dyn DownloadProgress,
    ) -> Result<DownloadResult, UpdateError> {
        // 1. Ensure download directory exists.
        tokio::fs::create_dir_all(&self.download_dir)
            .await
            .map_err(io_err)?;

        let partial = self.partial_path();

        // 2. Check for existing partial file.
        let mut offset: u64 = 0;
        let mut resumed = false;
        if let Ok(meta) = tokio::fs::metadata(&partial).await {
            if meta.len() > 0 {
                offset = meta.len();
                resumed = true;
            }
        }

        // 3. Build HTTP request (with Range header if resuming).
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(600))
            .build()
            .map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::NetworkUnreachable,
                    format!("failed to build HTTP client: {e}"),
                )
            })?;

        let mut req = client.get(&self.url);
        if resumed {
            req = req.header("Range", format!("bytes={}-", offset));
        }
        let resp = req.send().await.map_err(|e| {
            UpdateError::new(
                UpdateErrorCode::NetworkUnreachable,
                format!("GET {}: {e}", self.url),
            )
        })?;

        // 4. Handle response status.
        let status = resp.status();
        if resumed && status == reqwest::StatusCode::OK {
            // Server ignored Range header; restart from scratch.
            resumed = false;
            offset = 0;
        } else if !status.is_success() {
            return Err(UpdateError::new(
                UpdateErrorCode::NetworkUnreachable,
                format!("HTTP {status} from {}", self.url),
            ));
        }

        // 5. Open partial file for writing (append if resuming, create/truncate otherwise).
        let mut file = if resumed {
            tokio::fs::OpenOptions::new()
                .append(true)
                .open(&partial)
                .await
                .map_err(io_err)?
        } else {
            tokio::fs::File::create(&partial).await.map_err(io_err)?
        };

        // 6. Stream response body to file.
        let content_length = resp.content_length().unwrap_or(0);
        let total = offset + content_length;
        let mut bytes_done = offset;
        let mut last_report = bytes_done;

        let mut stream = resp.bytes_stream();
        while let Some(chunk_result) = stream.next().await {
            let chunk = chunk_result.map_err(|e| {
                UpdateError::new(
                    UpdateErrorCode::DownloadInterrupted,
                    format!("stream error: {e}"),
                )
            })?;
            file.write_all(&chunk).await.map_err(io_err)?;
            bytes_done += chunk.len() as u64;
            if bytes_done.saturating_sub(last_report) >= self.chunk_size as u64 {
                progress.on_progress(bytes_done, total);
                last_report = bytes_done;
            }
        }
        file.flush().await.map_err(io_err)?;
        drop(file);

        // 7. Verify size (before renaming — keep partial for resumption on mismatch).
        if bytes_done != self.expected_size {
            progress.on_cancelled();
            return Err(UpdateError::new(
                UpdateErrorCode::DownloadInterrupted,
                format!(
                    "size mismatch: expected {}, got {} (partial retained for resume)",
                    self.expected_size, bytes_done
                ),
            ));
        }

        // 8. Rename partial → final.
        let final_path = self.final_path();
        tokio::fs::rename(&partial, &final_path)
            .await
            .map_err(io_err)?;

        // 9. Compute and verify sha256.
        let sha = compute_file_sha256(&final_path).await?;
        if normalize_sha256(&sha) != normalize_sha256(&self.expected_sha256) {
            let _ = tokio::fs::remove_file(&final_path).await;
            return Err(UpdateError::new(
                UpdateErrorCode::DownloadChecksumMismatch,
                format!(
                    "sha256 mismatch: expected {}, got {} (file deleted)",
                    self.expected_sha256, sha
                ),
            ));
        }

        // 10. Final progress report.
        progress.on_progress(bytes_done, self.expected_size);

        Ok(DownloadResult {
            local_path: final_path.to_string_lossy().into_owned(),
            bytes_downloaded: bytes_done,
            sha256: sha,
            resumed,
        })
    }

    /// Cancel an in-progress download by deleting the `.partial` file.
    ///
    /// Idempotent: returns `Ok(())` if no partial file exists.
    /// Should only be called during the download phase (before the file is
    /// renamed to its final name).
    pub fn cancel(&self) -> Result<(), UpdateError> {
        let partial = self.partial_path();
        match std::fs::remove_file(&partial) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(UpdateError::new(
                UpdateErrorCode::Unknown,
                format!("failed to remove partial file: {e}"),
            )),
        }
    }
}

/// Compute the sha256 of a file, returned as `sha256:<hex>`.
async fn compute_file_sha256(path: &Path) -> Result<String, UpdateError> {
    let mut file = tokio::fs::File::open(path).await.map_err(io_err)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).await.map_err(io_err)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("sha256:{}", hex::encode(hasher.finalize())))
}

/// Convert an `io::Error` into an `UpdateError` with `DownloadInterrupted`.
fn io_err(e: std::io::Error) -> UpdateError {
    UpdateError::new(UpdateErrorCode::DownloadInterrupted, e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::net::TcpListener;

    /// No-op progress implementation for tests.
    struct NoopProgress;
    impl DownloadProgress for NoopProgress {
        fn on_progress(&self, _done: u64, _total: u64) {}
        fn on_cancelled(&self) {}
    }

    /// A tiny mock HTTP server that serves a fixed payload, optionally
    /// honoring `Range` requests for resume testing.
    struct MockServer {
        addr: std::net::SocketAddr,
        _handle: tokio::task::JoinHandle<()>,
    }

    impl MockServer {
        /// Start a server that serves `payload` at path `/bundle.test`.
        async fn start(payload: Vec<u8>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let handle = tokio::spawn(async move {
                if let Ok((mut socket, _)) = listener.accept().await {
                    // Read the HTTP request headers (up to \r\n\r\n).
                    let mut buf = vec![0u8; 4096];
                    let mut total = 0usize;
                    while total < buf.len() {
                        match socket.read(&mut buf[total..]).await {
                            Ok(0) => break,
                            Ok(n) => {
                                total += n;
                                if buf[..total].windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    let request = String::from_utf8_lossy(&buf[..total]);

                    // Check for Range header.
                    if let Some(range_start) = extract_range_start(&request) {
                        let remaining = &payload[range_start..];
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\n\
                             Content-Length: {}\r\n\
                             Content-Range: bytes {}-{}/{}\r\n\
                             Connection: close\r\n\r\n",
                            remaining.len(),
                            range_start,
                            payload.len() - 1,
                            payload.len()
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(remaining).await;
                    } else {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\n\
                             Content-Length: {}\r\n\
                             Connection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(&payload).await;
                    }
                    let _ = socket.shutdown().await;
                }
            });
            Self { addr, _handle: handle }
        }

        fn url(&self) -> String {
            format!("http://{}/bundle.test", self.addr)
        }
    }

    /// Extract the byte offset from a `Range: bytes=N-` header.
    fn extract_range_start(request: &str) -> Option<usize> {
        for line in request.lines() {
            let lower = line.to_lowercase();
            if lower.starts_with("range:") {
                let value = line[line.find(':').unwrap() + 1..].trim();
                if let Some(bytes_part) = value.strip_prefix("bytes=") {
                    if let Some(start_str) = bytes_part.split('-').next() {
                        return start_str.trim().parse().ok();
                    }
                }
            }
        }
        None
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn test_full_download_success() {
        let payload = b"AgentOS OTA bundle test payload.".repeat(20); // ~720 bytes
        let expected_sha = format!("sha256:{}", hex::encode(Sha256::digest(&payload)));
        let server = MockServer::start(payload.clone()).await;
        let dir = tempfile::tempdir().unwrap();

        let downloader = ResumableDownloader::new(
            server.url(),
            &expected_sha,
            payload.len() as u64,
            dir.path().to_str().unwrap(),
        );

        let result = downloader.download(&NoopProgress).await.unwrap();
        assert!(!result.resumed);
        assert_eq!(result.bytes_downloaded, payload.len() as u64);
        assert_eq!(result.sha256, expected_sha);

        let content = std::fs::read(&result.local_path).unwrap();
        assert_eq!(content, payload);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn test_checksum_mismatch() {
        let payload = b"payload for checksum mismatch test".to_vec();
        let server = MockServer::start(payload.clone()).await;
        let dir = tempfile::tempdir().unwrap();

        let downloader = ResumableDownloader::new(
            server.url(),
            "sha256:0000000000000000000000000000000000000000000000000000000000000000",
            payload.len() as u64,
            dir.path().to_str().unwrap(),
        );

        let err = downloader.download(&NoopProgress).await.unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::DownloadChecksumMismatch);

        // The final file should have been deleted.
        let final_path = dir.path().join("bundle.test");
        assert!(!final_path.exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn test_size_mismatch() {
        let payload = b"size mismatch payload".to_vec();
        let server = MockServer::start(payload.clone()).await;
        let dir = tempfile::tempdir().unwrap();

        // Claim expected_size is much larger than the actual payload.
        let downloader = ResumableDownloader::new(
            server.url(),
            "sha256:abc",
            999_999_999u64,
            dir.path().to_str().unwrap(),
        );

        let err = downloader.download(&NoopProgress).await.unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::DownloadInterrupted);

        // Partial file should be retained for future resumption.
        let partial = dir.path().join("download.partial");
        assert!(partial.exists());
        assert_eq!(std::fs::metadata(&partial).unwrap().len(), payload.len() as u64);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn test_resumable_from_partial() {
        let payload = b"0123456789".repeat(100); // 1000 bytes
        let partial_bytes = &payload[..500];

        // Pre-write the first 500 bytes to the partial file.
        let dir = tempfile::tempdir().unwrap();
        let partial_path = dir.path().join("download.partial");
        std::fs::write(&partial_path, partial_bytes).unwrap();

        let expected_sha = format!("sha256:{}", hex::encode(Sha256::digest(&payload)));
        let server = MockServer::start(payload.clone()).await;

        let downloader = ResumableDownloader::new(
            server.url(),
            &expected_sha,
            payload.len() as u64,
            dir.path().to_str().unwrap(),
        );

        let result = downloader.download(&NoopProgress).await.unwrap();
        assert!(result.resumed, "download should report resumed=true");
        assert_eq!(result.bytes_downloaded, payload.len() as u64);
        assert_eq!(result.sha256, expected_sha);

        // The final file should contain the full payload.
        let content = std::fs::read(&result.local_path).unwrap();
        assert_eq!(content, payload);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn test_progress_callback_invoked() {
        let payload = b"x".repeat(10_000);
        let expected_sha = format!("sha256:{}", hex::encode(Sha256::digest(&payload)));
        let server = MockServer::start(payload.clone()).await;
        let dir = tempfile::tempdir().unwrap();

        use std::sync::atomic::{AtomicU64, Ordering};
        let counter = std::sync::Arc::new(AtomicU64::new(0));
        let counter_clone = counter.clone();

        struct CountingProgress(std::sync::Arc<AtomicU64>);
        impl DownloadProgress for CountingProgress {
            fn on_progress(&self, _done: u64, _total: u64) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
            fn on_cancelled(&self) {}
        }

        let downloader = ResumableDownloader {
            url: server.url(),
            expected_sha256: expected_sha,
            expected_size: payload.len() as u64,
            download_dir: dir.path().to_str().unwrap().to_string(),
            chunk_size: 1024, // small chunk → multiple progress callbacks
        };

        let _result = downloader
            .download(&CountingProgress(counter_clone))
            .await
            .unwrap();
        assert!(counter.load(Ordering::SeqCst) > 1, "progress should be reported multiple times");
    }

    #[test]
    fn test_cancel_removes_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let partial_path = dir.path().join("download.partial");
        std::fs::write(&partial_path, b"partial data").unwrap();
        assert!(partial_path.exists());

        let downloader = ResumableDownloader::new(
            "http://example.com/bundle.test",
            "sha256:abc",
            100,
            dir.path().to_str().unwrap(),
        );
        downloader.cancel().unwrap();
        assert!(!partial_path.exists());
    }

    #[test]
    fn test_cancel_idempotent_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let downloader = ResumableDownloader::new(
            "http://example.com/bundle.test",
            "sha256:abc",
            100,
            dir.path().to_str().unwrap(),
        );
        // No partial file exists — should return Ok without error.
        downloader.cancel().expect("cancel with no partial should be Ok");
    }

    #[test]
    fn test_final_path_derives_from_url() {
        let downloader = ResumableDownloader::new(
            "https://releases.example/agentos/42.raucb?token=abc",
            "sha256:0",
            1,
            "/tmp/ota",
        );
        assert_eq!(
            downloader.final_path(),
            PathBuf::from("/tmp/ota/42.raucb")
        );
    }

    #[test]
    fn test_partial_path_constant() {
        let downloader = ResumableDownloader::new(
            "https://example.com/bundle.raucb",
            "sha256:0",
            1,
            "/tmp/ota",
        );
        assert_eq!(
            downloader.partial_path(),
            PathBuf::from("/tmp/ota/download.partial")
        );
    }

    #[tokio::test]
    async fn test_compute_file_sha256_known_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.bin");
        let content = b"known content for sha256";
        std::fs::write(&path, content).unwrap();

        let computed = compute_file_sha256(&path).await.unwrap();
        let expected = format!("sha256:{}", hex::encode(Sha256::digest(content)));
        assert_eq!(computed, expected);
    }

    /// Ensure the mock server is robust against slow accept cycles by giving
    /// the test a generous wait. This is a sanity smoke test, not a unit test
    /// of the downloader itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn test_mock_server_responds_quickly() {
        let payload = b"quick".to_vec();
        let server = MockServer::start(payload.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let expected_sha = format!("sha256:{}", hex::encode(Sha256::digest(&payload)));

        let downloader = ResumableDownloader::new(
            server.url(),
            &expected_sha,
            payload.len() as u64,
            dir.path().to_str().unwrap(),
        );

        // Wrap in a timeout to catch hangs.
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            downloader.download(&NoopProgress),
        )
        .await
        .expect("download should complete within 10s")
        .unwrap();

        assert_eq!(result.bytes_downloaded, 5);
    }
}
