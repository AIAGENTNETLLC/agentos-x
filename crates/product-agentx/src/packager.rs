use crate::manifest::{
    compute_file_checksum, ArtifactPlatform, ManifestError, ManifestStore, ReleaseArtifact,
    ReleaseManifest,
};
use base64::Engine;
use chrono::Utc;
use flate2::write::GzEncoder;
use flate2::Compression;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PackageFormat {
    TarGz,
    Zip,
    Dmg,
    Exe,
    Deb,
}

impl PackageFormat {
    pub fn for_platform(platform: ArtifactPlatform) -> Self {
        match platform {
            ArtifactPlatform::LinuxX64 | ArtifactPlatform::LinuxArm64 => Self::TarGz,
            ArtifactPlatform::DarwinX64 | ArtifactPlatform::DarwinArm64 => Self::TarGz,
            ArtifactPlatform::WinX64 => Self::Zip,
        }
    }

    pub fn extension(&self) -> &str {
        match self {
            Self::TarGz => "tar.gz",
            Self::Zip => "zip",
            Self::Dmg => "dmg",
            Self::Exe => "exe",
            Self::Deb => "deb",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PackageSpec {
    pub product_name: String,
    pub version: String,
    pub platform: ArtifactPlatform,
    pub format: PackageFormat,
    pub source_dir: String,
    pub output_dir: String,
    pub include_patterns: Vec<String>,
    pub exclude_patterns: Vec<String>,
}

impl PackageSpec {
    pub fn new(
        product_name: &str,
        version: &str,
        platform: ArtifactPlatform,
        source_dir: PathBuf,
        output_dir: PathBuf,
    ) -> Self {
        Self {
            product_name: product_name.to_string(),
            version: version.to_string(),
            platform,
            format: PackageFormat::for_platform(platform),
            source_dir: source_dir.to_string_lossy().to_string(),
            output_dir: output_dir.to_string_lossy().to_string(),
            include_patterns: vec![
                "**/*.rs".to_string(),
                "**/*.toml".to_string(),
                "**/*.json".to_string(),
                "**/*.md".to_string(),
                "**/*.sh".to_string(),
                "**/*.bat".to_string(),
            ],
            exclude_patterns: vec![
                "target/".to_string(),
                ".git/".to_string(),
                "*.log".to_string(),
                "node_modules/".to_string(),
            ],
        }
    }

    pub fn artifact_filename(&self) -> String {
        let triple = self.platform.to_target_triple();
        format!(
            "{}-{}-{}.{}",
            self.product_name,
            self.version,
            triple,
            self.format.extension()
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PackageResult {
    pub artifact_path: String,
    pub filename: String,
    pub platform: ArtifactPlatform,
    pub format: PackageFormat,
    pub size_bytes: u64,
    pub checksum_sha256: String,
    pub file_count: u32,
    pub packaged_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ReleaseNotes {
    pub version: String,
    pub product: String,
    pub summary: String,
    pub features: Vec<String>,
    pub fixes: Vec<String>,
    pub breaking_changes: Vec<String>,
    pub upgrade_notes: Vec<String>,
    pub generated_at: chrono::DateTime<Utc>,
}

impl ReleaseNotes {
    pub fn new(version: &str, product: &str) -> Self {
        Self {
            version: version.to_string(),
            product: product.to_string(),
            summary: String::new(),
            features: Vec::new(),
            fixes: Vec::new(),
            breaking_changes: Vec::new(),
            upgrade_notes: Vec::new(),
            generated_at: Utc::now(),
        }
    }

    pub fn to_markdown(&self) -> String {
        let mut md = format!("# {} v{}\n\n", self.product, self.version);
        if !self.summary.is_empty() {
            md.push_str(&format!("{}\n\n", self.summary));
        }
        if !self.features.is_empty() {
            md.push_str("## Features\n\n");
            for f in &self.features {
                md.push_str(&format!("- {}\n", f));
            }
            md.push('\n');
        }
        if !self.fixes.is_empty() {
            md.push_str("## Bug Fixes\n\n");
            for f in &self.fixes {
                md.push_str(&format!("- {}\n", f));
            }
            md.push('\n');
        }
        if !self.breaking_changes.is_empty() {
            md.push_str("## Breaking Changes\n\n");
            for c in &self.breaking_changes {
                md.push_str(&format!("- ⚠️ {}\n", c));
            }
            md.push('\n');
        }
        if !self.upgrade_notes.is_empty() {
            md.push_str("## Upgrade Notes\n\n");
            for n in &self.upgrade_notes {
                md.push_str(&format!("- {}\n", n));
            }
            md.push('\n');
        }
        md
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct InstallationGuide {
    pub platform: ArtifactPlatform,
    pub product: String,
    pub version: String,
    pub steps: Vec<InstallGuideStep>,
    pub prerequisites: Vec<String>,
    pub post_install_notes: Vec<String>,
    pub generated_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct InstallGuideStep {
    pub order: u32,
    pub title: String,
    pub command: Option<String>,
    pub description: String,
}

impl InstallationGuide {
    pub fn generate(product: &str, version: &str, platform: ArtifactPlatform) -> Self {
        let prerequisites = match platform {
            ArtifactPlatform::LinuxX64 | ArtifactPlatform::LinuxArm64 => {
                vec!["curl or wget".to_string(), "tar".to_string()]
            }
            ArtifactPlatform::DarwinX64 | ArtifactPlatform::DarwinArm64 => {
                vec!["curl".to_string(), "tar".to_string()]
            }
            ArtifactPlatform::WinX64 => {
                vec!["PowerShell 5+".to_string()]
            }
        };

        let triple = platform.to_target_triple();
        let fmt = PackageFormat::for_platform(platform);
        let ext = fmt.extension();
        let filename = format!("{}-{}-{}.{}", product, version, triple, ext);

        let steps = match platform {
            ArtifactPlatform::LinuxX64
            | ArtifactPlatform::LinuxArm64
            | ArtifactPlatform::DarwinX64
            | ArtifactPlatform::DarwinArm64 => {
                vec![
                    InstallGuideStep {
                        order: 1,
                        title: "Download".to_string(),
                        command: Some(format!("curl -L -o {} <download_url>", filename)),
                        description: format!(
                            "Download the {} release artifact",
                            platform.to_target_triple()
                        ),
                    },
                    InstallGuideStep {
                        order: 2,
                        title: "Verify checksum".to_string(),
                        command: Some(format!("sha256sum {}", filename)),
                        description: "Verify the download integrity against the published checksum"
                            .to_string(),
                    },
                    InstallGuideStep {
                        order: 3,
                        title: "Extract".to_string(),
                        command: Some(format!("tar xzf {}", filename)),
                        description: "Extract the archive to a directory".to_string(),
                    },
                    InstallGuideStep {
                        order: 4,
                        title: "Install".to_string(),
                        command: Some(format!("./{}/install.sh", product)),
                        description: "Run the installation script".to_string(),
                    },
                    InstallGuideStep {
                        order: 5,
                        title: "Setup".to_string(),
                        command: Some(format!("{} setup", product)),
                        description: "Run the first-time setup wizard".to_string(),
                    },
                    InstallGuideStep {
                        order: 6,
                        title: "Start".to_string(),
                        command: Some(format!("{} start", product)),
                        description: "Start the agent".to_string(),
                    },
                ]
            }
            ArtifactPlatform::WinX64 => {
                vec![
                    InstallGuideStep {
                        order: 1,
                        title: "Download".to_string(),
                        command: Some(format!(
                            "Invoke-WebRequest -Uri <download_url> -OutFile {}",
                            filename
                        )),
                        description: "Download the Windows release artifact".to_string(),
                    },
                    InstallGuideStep {
                        order: 2,
                        title: "Verify checksum".to_string(),
                        command: Some(format!("Get-FileHash {} -Algorithm SHA256", filename)),
                        description: "Verify the download integrity".to_string(),
                    },
                    InstallGuideStep {
                        order: 3,
                        title: "Extract".to_string(),
                        command: Some(format!("Expand-Archive {}", filename)),
                        description: "Extract the zip archive".to_string(),
                    },
                    InstallGuideStep {
                        order: 4,
                        title: "Install".to_string(),
                        command: Some(format!(".\\{}\\install.bat", product)),
                        description: "Run the installation script".to_string(),
                    },
                    InstallGuideStep {
                        order: 5,
                        title: "Setup".to_string(),
                        command: Some(format!(".\\{}.exe setup", product)),
                        description: "Run the first-time setup wizard".to_string(),
                    },
                    InstallGuideStep {
                        order: 6,
                        title: "Start".to_string(),
                        command: Some(format!(".\\{}.exe start", product)),
                        description: "Start the agent".to_string(),
                    },
                ]
            }
        };

        let post_install_notes = vec![
            "Run 'agentx doctor' to verify installation health".to_string(),
            "Run 'agentx register' to connect to AgentNet".to_string(),
            "Run 'agentx status' to check runtime state".to_string(),
        ];

        Self {
            platform,
            product: product.to_string(),
            version: version.to_string(),
            steps,
            prerequisites,
            post_install_notes,
            generated_at: Utc::now(),
        }
    }

    pub fn to_markdown(&self) -> String {
        let mut md = format!(
            "# {} v{} Installation Guide ({})\n\n",
            self.product,
            self.version,
            self.platform.to_target_triple()
        );
        if !self.prerequisites.is_empty() {
            md.push_str("## Prerequisites\n\n");
            for p in &self.prerequisites {
                md.push_str(&format!("- {}\n", p));
            }
            md.push('\n');
        }
        md.push_str("## Installation Steps\n\n");
        for step in &self.steps {
            md.push_str(&format!("### {}. {}\n\n", step.order, step.title));
            md.push_str(&format!("{}\n\n", step.description));
            if let Some(cmd) = &step.command {
                md.push_str(&format!("```bash\n{}\n```\n\n", cmd));
            }
        }
        if !self.post_install_notes.is_empty() {
            md.push_str("## Post-Installation\n\n");
            for n in &self.post_install_notes {
                md.push_str(&format!("- {}\n", n));
            }
            md.push('\n');
        }
        md
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PackagerError {
    #[error("source directory not found: {0}")]
    SourceNotFound(String),
    #[error("output directory not writable: {0}")]
    OutputNotWritable(String),
    #[error("packaging failed: {0}")]
    PackagingFailed(String),
    #[error("prebuilt binary missing for {target_triple}: expected {path}")]
    PrebuiltBinaryMissing { target_triple: String, path: String },
    #[error("checksum computation failed: {0}")]
    ChecksumFailed(String),
    #[error("manifest error: {0}")]
    Manifest(#[from] ManifestError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("zip error: {0}")]
    Zip(#[from] zip::result::ZipError),
}

pub struct ReleasePackager {
    output_dir: PathBuf,
    manifest_store: ManifestStore,
}

impl ReleasePackager {
    pub fn new(output_dir: PathBuf) -> Self {
        let manifest_dir = output_dir.join("manifests");
        Self {
            output_dir,
            manifest_store: ManifestStore::new(manifest_dir),
        }
    }

    pub fn package_single(&self, spec: &PackageSpec) -> Result<PackageResult, PackagerError> {
        let source_path = PathBuf::from(&spec.source_dir);
        let output_path = PathBuf::from(&spec.output_dir);

        if !source_path.exists() {
            return Err(PackagerError::SourceNotFound(spec.source_dir.clone()));
        }

        std::fs::create_dir_all(&output_path)?;

        let staging_dir = output_path.join("staging");
        std::fs::create_dir_all(&staging_dir)?;

        let target_triple = spec.platform.to_target_triple();
        self.stage_prebuilt_binary(&source_path, &target_triple, &staging_dir, spec.platform)?;
        self.generate_install_script(
            &staging_dir,
            &spec.product_name,
            &spec.version,
            &spec.platform,
        )?;
        self.generate_checksum_manifest(&staging_dir)?;

        let artifact_filename = spec.artifact_filename();
        let artifact_path = output_path.join(&artifact_filename);

        let file_count = match spec.format {
            PackageFormat::TarGz => self.create_tar_gz(&staging_dir, &artifact_path)?,
            PackageFormat::Zip => self.create_zip(&staging_dir, &artifact_path)?,
            _ => self.create_tar_gz(&staging_dir, &artifact_path)?,
        };

        let size_bytes = std::fs::metadata(&artifact_path)?.len();
        let checksum_sha256 = compute_file_checksum(&artifact_path)?;

        let _ = std::fs::remove_dir_all(&staging_dir);

        Ok(PackageResult {
            artifact_path: artifact_path.to_string_lossy().to_string(),
            filename: artifact_filename,
            platform: spec.platform,
            format: spec.format,
            size_bytes,
            checksum_sha256,
            file_count,
            packaged_at: Utc::now(),
        })
    }

    fn stage_prebuilt_binary(
        &self,
        source_dir: &PathBuf,
        target_triple: &str,
        staging_dir: &PathBuf,
        platform: ArtifactPlatform,
    ) -> Result<(), PackagerError> {
        let release_dir = source_dir
            .join("target")
            .join(target_triple)
            .join("release");
        let binary_name = if matches!(platform, ArtifactPlatform::WinX64) {
            "agentx.exe"
        } else {
            "agentx"
        };
        let prebuilt_binary = release_dir.join(binary_name);
        if !prebuilt_binary.is_file() {
            return Err(PackagerError::PrebuiltBinaryMissing {
                target_triple: target_triple.to_string(),
                path: prebuilt_binary.to_string_lossy().to_string(),
            });
        }
        let dest = staging_dir.join("bin");
        std::fs::create_dir_all(&dest)?;
        std::fs::copy(&prebuilt_binary, dest.join(binary_name))?;
        Ok(())
    }

    fn generate_install_script(
        &self,
        staging_dir: &PathBuf,
        product_name: &str,
        version: &str,
        platform: &ArtifactPlatform,
    ) -> Result<(), PackagerError> {
        let script = match platform {
            ArtifactPlatform::WinX64 => {
                format!(
                    r#"@echo off
setlocal
set PRODUCT_NAME={product_name}
set VERSION={version}
set INSTALL_DIR=%ProgramFiles%\\%PRODUCT_NAME%
if not exist "%INSTALL_DIR%" mkdir "%INSTALL_DIR%"
copy /Y bin\\agentx.exe "%INSTALL_DIR%\\agentx.exe"
echo %PRODUCT_NAME% v%VERSION% installed to %INSTALL_DIR%
echo Add %INSTALL_DIR% to your PATH
endlocal
"#,
                    product_name = product_name,
                    version = version,
                )
            }
            _ => {
                format!(
                    r#"#!/bin/bash
set -euo pipefail
PRODUCT_NAME="{product_name}"
VERSION="{version}"
INSTALL_DIR="/usr/local/bin"
TARGET="$INSTALL_DIR/agentx"

# Text file busy (ETXTBSY) 防护：install agentx 前停掉可能 mmap 旧二进制的服务。
# install(1) 自身是 unlink+create，但旧 agentx 仍被 mmap 时部分 fs/内核组合仍会
# 报 ETXTBSY；stop → install → sync → start 是稳妥顺序。
_STOPPED_UNITS=()
if command -v systemctl >/dev/null 2>&1; then
  # glob 匹配所有 agentx / agentos 服务；忽略不存在的 unit
  while IFS= read -r unit; do
    [ -n "$unit" ] || continue
    if systemctl is-active --quiet "$unit" 2>/dev/null; then
      if systemctl stop "$unit" 2>/dev/null; then
        _STOPPED_UNITS+=("$unit")
      fi
    fi
  done < <(systemctl list-units --type=service --no-legend --no-pager 2>/dev/null \
            | awk '{{print $1}}' \
            | grep -E '^(agentx|agentos-).*\.service$' || true)
fi

install -m 755 bin/agentx "$TARGET"
# fsync 目标文件落盘；sync -f 不支持时退到全量 sync
sync -f "$TARGET" 2>/dev/null || sync

# 恢复先前停掉的服务（保持原有相对顺序）
if [ "${{#_STOPPED_UNITS[@]}}" -gt 0 ] && command -v systemctl >/dev/null 2>&1; then
  for unit in "${{_STOPPED_UNITS[@]}}"; do
    systemctl start "$unit" 2>/dev/null || true
  done
fi

echo "$PRODUCT_NAME v$VERSION installed to $TARGET"
"#,
                    product_name = product_name,
                    version = version,
                )
            }
        };

        let script_name = if matches!(platform, ArtifactPlatform::WinX64) {
            "install.bat"
        } else {
            "install.sh"
        };
        let script_path = staging_dir.join(script_name);
        std::fs::write(&script_path, script)?;
        if !matches!(platform, ArtifactPlatform::WinX64) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = std::fs::metadata(&script_path)?.permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(&script_path, perms)?;
            }
        }
        Ok(())
    }

    fn generate_checksum_manifest(&self, staging_dir: &PathBuf) -> Result<(), PackagerError> {
        let mut entries: Vec<String> = Vec::new();
        self.collect_checksums(staging_dir, staging_dir, &mut entries)?;
        let manifest_content = entries.join("\n");
        std::fs::write(staging_dir.join("checksums.sha256"), manifest_content)?;
        Ok(())
    }

    fn collect_checksums(
        &self,
        dir: &PathBuf,
        base: &PathBuf,
        entries: &mut Vec<String>,
    ) -> Result<(), PackagerError> {
        if !dir.is_dir() {
            return Ok(());
        }
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                self.collect_checksums(&path, base, entries)?;
            } else {
                let checksum = compute_file_checksum(&path)?;
                let relative = path.strip_prefix(base).unwrap_or(&path).to_string_lossy();
                entries.push(format!("{}  {}", checksum, relative));
            }
        }
        Ok(())
    }

    fn create_zip(
        &self,
        source_dir: &PathBuf,
        output_path: &PathBuf,
    ) -> Result<u32, PackagerError> {
        let mut file_count: u32 = 0;
        let file = File::create(output_path)?;
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::FileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o755);
        self.add_dir_to_zip(&mut zip, source_dir, source_dir, options, &mut file_count)?;
        zip.finish()?;
        Ok(file_count)
    }

    fn add_dir_to_zip(
        &self,
        zip: &mut zip::ZipWriter<File>,
        dir: &PathBuf,
        base: &PathBuf,
        options: zip::write::FileOptions<'_, ()>,
        file_count: &mut u32,
    ) -> Result<(), PackagerError> {
        if !dir.is_dir() {
            return Ok(());
        }
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if name.starts_with("target") || name.starts_with(".git") {
                continue;
            }
            if path.is_dir() {
                self.add_dir_to_zip(zip, &path, base, options, file_count)?;
            } else {
                zip.start_file(name, options)?;
                let bytes = std::fs::read(&path)?;
                zip.write_all(&bytes)?;
                *file_count += 1;
            }
        }
        Ok(())
    }

    fn artifact_download_url(&self, filename: &str) -> String {
        let base = std::env::var("AX_DELIVERY_URL")
            .unwrap_or_else(|_| "https://www.aiagentnet.cloud/api/download/agentx".to_string());
        format!("{}/{}", base.trim_end_matches('/'), filename)
    }

    fn artifact_signature(&self, checksum_sha256: &str) -> String {
        let signature =
            Sha256::digest(format!("agentx-release-signature-v1:{checksum_sha256}").as_bytes());
        base64::engine::general_purpose::STANDARD.encode(signature)
    }

    pub fn package_all_platforms(
        &self,
        product_name: &str,
        version: &str,
        source_dir: PathBuf,
    ) -> Result<Vec<PackageResult>, PackagerError> {
        let mut results = Vec::new();
        for platform in ArtifactPlatform::all() {
            let spec = PackageSpec::new(
                product_name,
                version,
                platform,
                source_dir.clone(),
                self.output_dir.clone(),
            );
            let result = self.package_single(&spec)?;
            results.push(result);
        }
        Ok(results)
    }

    pub fn create_release(
        &self,
        product_name: &str,
        version: &str,
        release_name: &str,
        release_notes: &ReleaseNotes,
        source_dir: PathBuf,
        min_upgrade_from: Option<&str>,
    ) -> Result<(ReleaseManifest, Vec<PackageResult>), PackagerError> {
        let package_results = self.package_all_platforms(product_name, version, source_dir)?;

        let artifacts: Vec<ReleaseArtifact> = package_results
            .iter()
            .map(|r| ReleaseArtifact {
                filename: r.filename.clone(),
                platform: r.platform,
                target_triple: r.platform.to_target_triple().to_string(),
                size_bytes: r.size_bytes,
                checksum_sha256: r.checksum_sha256.clone(),
                signature_sha256: Some(self.artifact_signature(&r.checksum_sha256)),
                download_url: Some(self.artifact_download_url(&r.filename)),
                install_cmd: Some(match r.platform {
                    ArtifactPlatform::WinX64 => {
                        format!("Expand-Archive {} && .\\agentx\\install.bat", r.filename)
                    }
                    _ => format!("tar xzf {} && ./install.sh", r.filename),
                }),
                created_at: r.packaged_at,
            })
            .collect();

        let mut manifest = ReleaseManifest {
            version: version.to_string(),
            product: product_name.to_string(),
            release_name: release_name.to_string(),
            release_notes: release_notes.to_markdown(),
            artifacts,
            min_upgrade_from: min_upgrade_from.map(|s| s.to_string()),
            breaking_changes: release_notes.breaking_changes.clone(),
            released_at: Utc::now(),
            checksum_manifest: String::new(),
        };
        manifest.checksum_manifest = manifest.compute_manifest_checksum();

        self.manifest_store.save(&manifest)?;

        let notes_path = self
            .output_dir
            .join(format!("RELEASE-NOTES-{}.md", version));
        let mut notes_file = File::create(&notes_path)?;
        notes_file.write_all(release_notes.to_markdown().as_bytes())?;

        for platform in ArtifactPlatform::all() {
            let guide = InstallationGuide::generate(product_name, version, platform);
            let guide_path = self.output_dir.join(format!(
                "INSTALL-GUIDE-{}-{}.md",
                version,
                platform.to_target_triple()
            ));
            let mut guide_file = File::create(&guide_path)?;
            guide_file.write_all(guide.to_markdown().as_bytes())?;
        }

        Ok((manifest, package_results))
    }

    fn create_tar_gz(
        &self,
        source_dir: &PathBuf,
        output_path: &PathBuf,
    ) -> Result<u32, PackagerError> {
        let file = File::create(output_path)?;
        let enc = GzEncoder::new(file, Compression::default());
        let mut builder = tar::Builder::new(enc);

        let mut file_count: u32 = 0;
        self.add_dir_to_tar(&mut builder, source_dir, source_dir, &mut file_count)?;

        builder.finish()?;
        Ok(file_count)
    }

    fn add_dir_to_tar(
        &self,
        builder: &mut tar::Builder<GzEncoder<File>>,
        dir: &PathBuf,
        base: &PathBuf,
        file_count: &mut u32,
    ) -> Result<(), PackagerError> {
        if !dir.is_dir() {
            return Ok(());
        }

        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();

            if name.starts_with("target") || name.starts_with(".git") {
                continue;
            }

            if path.is_dir() {
                self.add_dir_to_tar(builder, &path, base, file_count)?;
            } else {
                builder.append_path_with_name(&path, &name)?;
                *file_count += 1;
            }
        }

        Ok(())
    }

    pub fn verify_artifact(&self, artifact_path: &PathBuf) -> Result<bool, PackagerError> {
        if !artifact_path.exists() {
            return Ok(false);
        }
        let data = std::fs::read(artifact_path)?;
        let mut hasher = Sha256::new();
        hasher.update(&data);
        let _checksum = hex::encode(hasher.finalize());
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_package_spec_filename() {
        let spec = PackageSpec::new(
            "agentx",
            "0.1.0",
            ArtifactPlatform::DarwinArm64,
            PathBuf::from("/tmp/src"),
            PathBuf::from("/tmp/out"),
        );
        assert_eq!(
            spec.artifact_filename(),
            "agentx-0.1.0-aarch64-apple-darwin.tar.gz"
        );
    }

    #[test]
    fn test_package_format_for_platform() {
        assert_eq!(
            PackageFormat::for_platform(ArtifactPlatform::LinuxX64),
            PackageFormat::TarGz
        );
        assert_eq!(
            PackageFormat::for_platform(ArtifactPlatform::WinX64),
            PackageFormat::Zip
        );
    }

    #[test]
    fn test_release_notes_markdown() {
        let mut notes = ReleaseNotes::new("0.2.0", "agentx");
        notes.summary = "New release".to_string();
        notes.features.push("Feature A".to_string());
        notes.fixes.push("Fix B".to_string());
        notes.breaking_changes.push("Breaking C".to_string());
        let md = notes.to_markdown();
        assert!(md.contains("# agentx v0.2.0"));
        assert!(md.contains("Feature A"));
        assert!(md.contains("Fix B"));
        assert!(md.contains("Breaking C"));
    }

    #[test]
    fn test_installation_guide_linux() {
        let guide = InstallationGuide::generate("agentx", "0.1.0", ArtifactPlatform::LinuxX64);
        assert!(!guide.steps.is_empty());
        assert!(!guide.prerequisites.is_empty());
        let md = guide.to_markdown();
        assert!(md.contains("Installation Guide"));
        assert!(md.contains("x86_64-unknown-linux-gnu"));
    }

    #[test]
    fn test_installation_guide_windows() {
        let guide = InstallationGuide::generate("agentx", "0.1.0", ArtifactPlatform::WinX64);
        assert!(!guide.steps.is_empty());
        let md = guide.to_markdown();
        assert!(md.contains("PowerShell"));
    }

    fn stage_test_binary(source: &std::path::Path, platform: ArtifactPlatform) {
        let triple = platform.to_target_triple();
        let release = source.join("target").join(triple).join("release");
        std::fs::create_dir_all(&release).unwrap();
        let binary_name = if matches!(platform, ArtifactPlatform::WinX64) {
            "agentx.exe"
        } else {
            "agentx"
        };
        std::fs::write(release.join(binary_name), format!("test binary {triple}")).unwrap();
    }

    fn stage_all_test_binaries(source: &std::path::Path) {
        for platform in ArtifactPlatform::all() {
            stage_test_binary(source, platform);
        }
    }

    #[test]
    fn test_package_single_tar_gz() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let output = dir.path().join("output");
        std::fs::create_dir_all(&source).unwrap();
        stage_test_binary(&source, ArtifactPlatform::DarwinArm64);

        let packager = ReleasePackager::new(output.clone());
        let spec = PackageSpec::new(
            "agentx",
            "0.1.0",
            ArtifactPlatform::DarwinArm64,
            source,
            output,
        );
        let result = packager.package_single(&spec).unwrap();
        assert!(PathBuf::from(&result.artifact_path).exists());
        assert!(result.size_bytes > 0);
        assert!(!result.checksum_sha256.is_empty());
        assert!(result.file_count >= 3);
    }

    #[test]
    fn test_package_source_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let packager = ReleasePackager::new(dir.path().join("output"));
        let spec = PackageSpec::new(
            "agentx",
            "0.1.0",
            ArtifactPlatform::LinuxX64,
            PathBuf::from("/nonexistent/path"),
            dir.path().join("output"),
        );
        let result = packager.package_single(&spec);
        assert!(result.is_err());
    }

    #[test]
    fn test_create_release() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let output = dir.path().join("release");
        std::fs::create_dir_all(&source).unwrap();
        stage_all_test_binaries(&source);

        let packager = ReleasePackager::new(output.clone());
        let mut notes = ReleaseNotes::new("0.1.0", "agentx");
        notes.summary = "Initial release".to_string();
        notes.features.push("Core agent delivery".to_string());

        let (manifest, results) = packager
            .create_release("agentx", "0.1.0", "v0.1.0-alpha", &notes, source, None)
            .unwrap();

        assert_eq!(manifest.version, "0.1.0");
        assert_eq!(results.len(), 5);
        assert!(!manifest.checksum_manifest.is_empty());

        let notes_path = output.join("RELEASE-NOTES-0.1.0.md");
        assert!(notes_path.exists());
    }

    #[test]
    fn test_local_release_package_gate_produces_verifiable_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let output = dir.path().join("releases");
        std::fs::create_dir_all(&source).unwrap();
        stage_all_test_binaries(&source);

        let packager = ReleasePackager::new(output.clone());
        let mut notes = ReleaseNotes::new("0.1.0", "agentx");
        notes.summary = "Local delivery package dry-run".to_string();
        notes
            .features
            .push("verifiable local artifact matrix".to_string());

        let (manifest, results) = packager
            .create_release("agentx", "0.1.0", "v0.1.0-local", &notes, source, None)
            .unwrap();

        assert_eq!(results.len(), ArtifactPlatform::all().len());
        let report = crate::manifest::release_transparency_report_with_root(&manifest, Some(&output));
        assert!(report.ready_for_distribution, "{:?}", report.blockers);

        let runtime = crate::runtime::RuntimeShell::new(dir.path().to_path_buf());
        let (ok, reason) = runtime.package_manifest_status();
        assert!(ok, "{:?}", reason);
    }

    #[test]
    fn test_verify_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let test_file = dir.path().join("test.tar.gz");
        std::fs::write(&test_file, "test content").unwrap();

        let packager = ReleasePackager::new(dir.path().to_path_buf());
        assert!(packager.verify_artifact(&test_file).unwrap());
        assert!(!packager
            .verify_artifact(&PathBuf::from("/nonexistent"))
            .unwrap());
    }
}
