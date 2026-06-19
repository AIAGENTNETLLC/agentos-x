use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStatus {
    NotInstalled,
    Installed,
    Running,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServiceScope {
    System,
    User,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OsPlatform {
    Linux,
    MacOS,
    Windows,
}

impl OsPlatform {
    pub fn current() -> Self {
        match std::env::consts::OS {
            "linux" => Self::Linux,
            "macos" => Self::MacOS,
            "windows" => Self::Windows,
            _ => Self::Linux,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ServiceConfig {
    pub service_name: String,
    pub display_name: String,
    pub description: String,
    pub executable_path: String,
    pub working_directory: String,
    pub arguments: Vec<String>,
    pub auto_start: bool,
    pub restart_on_failure: bool,
    pub restart_delay_seconds: u32,
    pub run_as_user: Option<String>,
    pub environment: Vec<(String, String)>,
}

impl ServiceConfig {
    pub fn for_agentx(home: &str, executable: &str) -> Self {
        Self {
            service_name: "com.agentnet.agentx".to_string(),
            display_name: "AGENT X - Agent Runtime".to_string(),
            description: "AgentNet Agent Terminal Delivery Runtime".to_string(),
            executable_path: executable.to_string(),
            working_directory: home.to_string(),
            arguments: vec![
                "run-daemon".to_string(),
                "--restart-policy".to_string(),
                "on_failure".to_string(),
            ],
            auto_start: true,
            restart_on_failure: true,
            restart_delay_seconds: 5,
            run_as_user: None,
            environment: vec![
                ("AGENTX_HOME".to_string(), home.to_string()),
                ("RUST_LOG".to_string(), "info".to_string()),
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ServiceInfo {
    pub service_name: String,
    pub status: ServiceStatus,
    pub pid: Option<u32>,
    pub installed_at: Option<DateTime<Utc>>,
    pub started_at: Option<DateTime<Utc>>,
    pub restart_count: u32,
    pub platform: OsPlatform,
    #[serde(default = "default_service_scope")]
    pub scope: ServiceScope,
}

fn default_service_scope() -> ServiceScope {
    ServiceScope::System
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct TrayConfig {
    pub enabled: bool,
    pub icon_path: Option<String>,
    pub tooltip: String,
    pub menu_items: Vec<TrayMenuItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct TrayMenuItem {
    pub id: String,
    pub label: String,
    pub action: TrayAction,
    pub separator_before: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub enum TrayAction {
    ShowStatus,
    Start,
    Stop,
    Restart,
    OpenConfig,
    Doctor,
    Quit,
}

impl Default for TrayConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            icon_path: None,
            tooltip: "AGENT X".to_string(),
            menu_items: vec![
                TrayMenuItem {
                    id: "status".to_string(),
                    label: "Status".to_string(),
                    action: TrayAction::ShowStatus,
                    separator_before: false,
                    enabled: true,
                },
                TrayMenuItem {
                    id: "start".to_string(),
                    label: "Start".to_string(),
                    action: TrayAction::Start,
                    separator_before: false,
                    enabled: true,
                },
                TrayMenuItem {
                    id: "stop".to_string(),
                    label: "Stop".to_string(),
                    action: TrayAction::Stop,
                    separator_before: false,
                    enabled: true,
                },
                TrayMenuItem {
                    id: "restart".to_string(),
                    label: "Restart".to_string(),
                    action: TrayAction::Restart,
                    separator_before: false,
                    enabled: true,
                },
                TrayMenuItem {
                    id: "doctor".to_string(),
                    label: "Doctor".to_string(),
                    action: TrayAction::Doctor,
                    separator_before: true,
                    enabled: true,
                },
                TrayMenuItem {
                    id: "config".to_string(),
                    label: "Open Config".to_string(),
                    action: TrayAction::OpenConfig,
                    separator_before: false,
                    enabled: true,
                },
                TrayMenuItem {
                    id: "quit".to_string(),
                    label: "Quit".to_string(),
                    action: TrayAction::Quit,
                    separator_before: true,
                    enabled: true,
                },
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AutoStartConfig {
    pub enabled: bool,
    pub launch_path: Option<String>,
    pub plist_path: Option<String>,
    pub registry_key: Option<String>,
    pub systemd_unit_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SystemIntegrationState {
    pub platform: OsPlatform,
    pub service: Option<ServiceInfo>,
    pub tray: TrayConfig,
    pub auto_start: AutoStartConfig,
    pub last_check_at: DateTime<Utc>,
}

impl Default for SystemIntegrationState {
    fn default() -> Self {
        Self {
            platform: OsPlatform::current(),
            service: None,
            tray: TrayConfig::default(),
            auto_start: AutoStartConfig {
                enabled: false,
                launch_path: None,
                plist_path: None,
                registry_key: None,
                systemd_unit_path: None,
            },
            last_check_at: Utc::now(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SystemError {
    #[error("service not installed")]
    ServiceNotInstalled,
    #[error("service already installed: {0}")]
    ServiceAlreadyInstalled(String),
    #[error("service install failed: {0}")]
    ServiceInstallFailed(String),
    #[error("service uninstall failed: {0}")]
    ServiceUninstallFailed(String),
    #[error("service start failed: {0}")]
    ServiceStartFailed(String),
    #[error("service stop failed: {0}")]
    ServiceStopFailed(String),
    #[error("auto-start config failed: {0}")]
    AutoStartFailed(String),
    #[error("tray integration not available: {0}")]
    TrayNotAvailable(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("platform not supported: {0:?}")]
    PlatformNotSupported(OsPlatform),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub struct SystemIntegration {
    storage_path: PathBuf,
    state: SystemIntegrationState,
}

impl SystemIntegration {
    pub fn new(storage_path: PathBuf) -> Self {
        Self {
            storage_path,
            state: SystemIntegrationState::default(),
        }
    }

    pub fn state(&self) -> &SystemIntegrationState {
        &self.state
    }

    pub fn platform(&self) -> OsPlatform {
        self.state.platform
    }

    fn state_path(&self) -> PathBuf {
        self.storage_path.join("system_integration.json")
    }

    pub fn install_service(&mut self, config: &ServiceConfig) -> Result<ServiceInfo, SystemError> {
        if self.state.service.is_some() {
            return Err(SystemError::ServiceAlreadyInstalled(
                config.service_name.clone(),
            ));
        }

        let scope = match self.state.platform {
            OsPlatform::MacOS => self.install_launchd(config)?,
            OsPlatform::Linux => self.install_systemd(config)?,
            OsPlatform::Windows => self.install_windows_service(config)?,
        };

        let info = ServiceInfo {
            service_name: config.service_name.clone(),
            status: ServiceStatus::Installed,
            pid: None,
            installed_at: Some(Utc::now()),
            started_at: None,
            restart_count: 0,
            platform: self.state.platform,
            scope,
        };

        self.state.service = Some(info.clone());
        self.save_state()?;

        Ok(info)
    }

    pub fn uninstall_service(&mut self) -> Result<(), SystemError> {
        let service = self
            .state
            .service
            .as_ref()
            .ok_or(SystemError::ServiceNotInstalled)?
            .clone();
        let service_name = service.service_name;

        match self.state.platform {
            OsPlatform::MacOS => self.uninstall_launchd(&service_name, service.scope)?,
            OsPlatform::Linux => self.uninstall_systemd(&service_name, service.scope)?,
            OsPlatform::Windows => self.uninstall_windows_service(&service_name)?,
        }

        self.state.service = None;
        self.save_state()?;
        Ok(())
    }

    pub fn enable_auto_start(&mut self, config: &ServiceConfig) -> Result<(), SystemError> {
        match self.state.platform {
            OsPlatform::MacOS => {
                let plist_path = format!("/Library/LaunchAgents/{}.plist", config.service_name);
                self.state.auto_start.plist_path = Some(plist_path);
            }
            OsPlatform::Linux => {
                let unit_path = format!("/etc/systemd/system/{}.service", config.service_name);
                self.state.auto_start.systemd_unit_path = Some(unit_path);
            }
            OsPlatform::Windows => {
                let registry_key = format!(
                    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run\{}",
                    config.display_name
                );
                self.state.auto_start.registry_key = Some(registry_key);
            }
        }
        self.state.auto_start.enabled = true;
        self.save_state()?;
        Ok(())
    }

    pub fn disable_auto_start(&mut self) -> Result<(), SystemError> {
        self.state.auto_start.enabled = false;
        self.save_state()?;
        Ok(())
    }

    pub fn configure_tray(&mut self, config: TrayConfig) -> Result<(), SystemError> {
        self.state.tray = config;
        self.save_state()?;
        Ok(())
    }

    pub fn service_status(&self) -> ServiceStatus {
        self.state
            .service
            .as_ref()
            .map(|service| service.status)
            .unwrap_or(ServiceStatus::NotInstalled)
    }

    pub fn refresh_service_status(&mut self) -> ServiceStatus {
        let Some(service) = self.state.service.as_ref() else {
            return ServiceStatus::NotInstalled;
        };
        let service_name = service.service_name.clone();
        let scope = service.scope;
        let observed = match self.state.platform {
            OsPlatform::MacOS => self.query_launchd_status(&service_name, scope),
            OsPlatform::Linux => self.query_systemd_status(&service_name, scope),
            OsPlatform::Windows => self.query_windows_service_status(&service_name),
        };
        if let Ok((status, pid)) = observed {
            if let Some(ref mut service) = self.state.service {
                service.status = status;
                service.pid = pid;
                if status == ServiceStatus::Running && service.started_at.is_none() {
                    service.started_at = Some(Utc::now());
                }
            }
            let _ = self.save_state();
            status
        } else {
            service.status
        }
    }

    fn launchd_domain(&self, service_name: &str, scope: ServiceScope) -> String {
        match scope {
            ServiceScope::System => format!("system/{}", service_name),
            ServiceScope::User => {
                let uid = Command::new("id")
                    .arg("-u")
                    .output()
                    .ok()
                    .and_then(|out| String::from_utf8(out.stdout).ok())
                    .map(|uid| uid.trim().to_string())
                    .filter(|uid| !uid.is_empty())
                    .unwrap_or_else(|| "0".to_string());
                format!("gui/{}/{}", uid, service_name)
            }
        }
    }

    fn query_launchd_status(
        &self,
        service_name: &str,
        scope: ServiceScope,
    ) -> Result<(ServiceStatus, Option<u32>), SystemError> {
        let domain = self.launchd_domain(service_name, scope);
        let output = Command::new("launchctl")
            .args(["print", &domain])
            .output()
            .map_err(|e| {
                SystemError::ServiceStartFailed(format!("launchctl print failed: {}", e))
            })?;
        if !output.status.success() {
            return Ok((ServiceStatus::Stopped, None));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let pid = stdout.lines().find_map(|line| {
            let line = line.trim();
            line.strip_prefix("pid = ")
                .and_then(|v| v.parse::<u32>().ok())
        });
        Ok((
            if pid.is_some() {
                ServiceStatus::Running
            } else {
                ServiceStatus::Installed
            },
            pid,
        ))
    }

    fn query_systemd_status(
        &self,
        service_name: &str,
        scope: ServiceScope,
    ) -> Result<(ServiceStatus, Option<u32>), SystemError> {
        let mut active = Command::new("systemctl");
        if scope == ServiceScope::User {
            active.arg("--user");
        }
        let active = active
            .args(["is-active", service_name])
            .output()
            .map_err(|e| {
                SystemError::ServiceStartFailed(format!("systemctl is-active failed: {}", e))
            })?;
        let status = if active.status.success() {
            ServiceStatus::Running
        } else {
            let text = String::from_utf8_lossy(&active.stdout);
            if text.trim() == "failed" {
                ServiceStatus::Failed
            } else {
                ServiceStatus::Stopped
            }
        };
        let mut pid_command = Command::new("systemctl");
        if scope == ServiceScope::User {
            pid_command.arg("--user");
        }
        let pid_output = pid_command
            .args(["show", service_name, "--property", "MainPID", "--value"])
            .output()
            .ok();
        let pid = pid_output
            .as_ref()
            .and_then(|out| String::from_utf8(out.stdout.clone()).ok())
            .and_then(|s| s.trim().parse::<u32>().ok())
            .filter(|pid| *pid > 0);
        Ok((status, pid))
    }

    fn query_windows_service_status(
        &self,
        service_name: &str,
    ) -> Result<(ServiceStatus, Option<u32>), SystemError> {
        let output = Command::new("sc")
            .args(["query", service_name])
            .output()
            .map_err(|e| SystemError::ServiceStartFailed(format!("sc query failed: {}", e)))?;
        if !output.status.success() {
            return Ok((ServiceStatus::NotInstalled, None));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let status = if stdout.contains("RUNNING") {
            ServiceStatus::Running
        } else if stdout.contains("STOPPED") {
            ServiceStatus::Stopped
        } else {
            ServiceStatus::Installed
        };
        Ok((status, None))
    }

    pub fn generate_launchd_plist(&self, config: &ServiceConfig) -> String {
        let env_pairs: Vec<String> = config
            .environment
            .iter()
            .map(|(k, v)| format!("<key>{}</key><string>{}</string>", k, v))
            .collect();

        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{service_name}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{executable}</string>
{args}
    </array>
    <key>WorkingDirectory</key>
    <string>{work_dir}</string>
    <key>RunAtLoad</key>
    <{auto_start}/>
    <key>KeepAlive</key>
    <{restart}/>
    <key>EnvironmentVariables</key>
    <dict>
{env}
    </dict>
</dict>
</plist>"#,
            service_name = config.service_name,
            executable = config.executable_path,
            args = config
                .arguments
                .iter()
                .map(|a| format!("        <string>{}</string>", a))
                .collect::<Vec<_>>()
                .join("\n"),
            work_dir = config.working_directory,
            auto_start = if config.auto_start { "true" } else { "false" },
            restart = if config.restart_on_failure {
                "true"
            } else {
                "false"
            },
            env = env_pairs.join("\n"),
        )
    }

    pub fn generate_systemd_unit(&self, config: &ServiceConfig) -> String {
        self.generate_systemd_unit_for_scope(config, ServiceScope::System)
    }

    fn generate_systemd_unit_for_scope(
        &self,
        config: &ServiceConfig,
        scope: ServiceScope,
    ) -> String {
        let env_lines: Vec<String> = config
            .environment
            .iter()
            .map(|(k, v)| format!("Environment=\"{}={}\"", k, v))
            .collect();
        let user_line = match scope {
            ServiceScope::System => {
                format!("User={}", config.run_as_user.as_deref().unwrap_or("nobody"))
            }
            ServiceScope::User => String::new(),
        };
        let wanted_by = match scope {
            ServiceScope::System => "multi-user.target",
            ServiceScope::User => "default.target",
        };

        format!(
            r#"[Unit]
Description={description}
After=network.target

[Service]
Type=simple
ExecStart={executable} {args}
WorkingDirectory={work_dir}
Restart={restart}
RestartSec={restart_delay}
{env}
{user_line}

[Install]
WantedBy={wanted_by}"#,
            description = config.description,
            executable = config.executable_path,
            args = config.arguments.join(" "),
            work_dir = config.working_directory,
            restart = if config.restart_on_failure {
                "on-failure"
            } else {
                "no"
            },
            restart_delay = config.restart_delay_seconds,
            env = env_lines.join("\n"),
            user_line = user_line,
            wanted_by = wanted_by,
        )
    }

    fn user_launchd_plist_path(service_name: &str) -> Result<PathBuf, SystemError> {
        let home = std::env::var("HOME").map_err(|_| {
            SystemError::ServiceInstallFailed(
                "HOME is required for user launchd fallback".to_string(),
            )
        })?;
        Ok(PathBuf::from(home)
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{}.plist", service_name)))
    }

    fn system_launchd_plist_path(service_name: &str) -> PathBuf {
        PathBuf::from(format!("/Library/LaunchDaemons/{}.plist", service_name))
    }

    fn legacy_launchd_agents_path(service_name: &str) -> PathBuf {
        PathBuf::from(format!("/Library/LaunchAgents/{}.plist", service_name))
    }

    fn launchd_plist_path(service_name: &str, scope: ServiceScope) -> Result<PathBuf, SystemError> {
        match scope {
            ServiceScope::System => Ok(Self::system_launchd_plist_path(service_name)),
            ServiceScope::User => Self::user_launchd_plist_path(service_name),
        }
    }

    fn install_launchd(&self, config: &ServiceConfig) -> Result<ServiceScope, SystemError> {
        match self.install_launchd_scoped(config, ServiceScope::System) {
            Ok(()) => Ok(ServiceScope::System),
            Err(system_error) => match self.install_launchd_scoped(config, ServiceScope::User) {
                Ok(()) => Ok(ServiceScope::User),
                Err(user_error) => Err(SystemError::ServiceInstallFailed(format!(
                    "system launchd install failed: {}; user launchd fallback failed: {}",
                    system_error, user_error
                ))),
            },
        }
    }

    fn install_launchd_scoped(
        &self,
        config: &ServiceConfig,
        scope: ServiceScope,
    ) -> Result<(), SystemError> {
        let plist_content = self.generate_launchd_plist(config);
        let plist_path = Self::launchd_plist_path(&config.service_name, scope)?;
        if let Some(parent) = plist_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&plist_path, plist_content).map_err(|e| {
            SystemError::ServiceInstallFailed(format!(
                "failed to write plist to {}: {}",
                plist_path.display(),
                e
            ))
        })?;

        let output = std::process::Command::new("launchctl")
            .args(["load", "-w"])
            .arg(&plist_path)
            .output();

        match output {
            Ok(out) if out.status.success() => Ok(()),
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let _ = std::fs::remove_file(&plist_path);
                Err(SystemError::ServiceInstallFailed(format!(
                    "launchctl load failed for {:?} service: {}",
                    scope,
                    stderr.trim()
                )))
            }
            Err(e) => {
                let _ = std::fs::remove_file(&plist_path);
                Err(SystemError::ServiceInstallFailed(format!(
                    "launchctl execution failed for {:?} service: {}",
                    scope, e
                )))
            }
        }
    }

    fn uninstall_launchd(
        &self,
        service_name: &str,
        scope: ServiceScope,
    ) -> Result<(), SystemError> {
        let plist_path = Self::launchd_plist_path(service_name, scope)?;

        let mut paths = vec![plist_path];
        if scope == ServiceScope::System {
            let legacy_path = Self::legacy_launchd_agents_path(service_name);
            if !paths.iter().any(|path| path == &legacy_path) {
                paths.push(legacy_path);
            }
        }

        for plist_path in paths {
            if plist_path.exists() {
                let output = std::process::Command::new("launchctl")
                    .args(["unload", "-w"])
                    .arg(&plist_path)
                    .output();

                match output {
                    Ok(out) if out.status.success() => {}
                    Ok(out) => {
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        return Err(SystemError::ServiceUninstallFailed(format!(
                            "launchctl unload failed for {:?} service at {}: {}",
                            scope,
                            plist_path.display(),
                            stderr.trim()
                        )));
                    }
                    Err(e) => {
                        return Err(SystemError::ServiceUninstallFailed(format!(
                            "launchctl execution failed for {:?} service at {}: {}",
                            scope,
                            plist_path.display(),
                            e
                        )));
                    }
                }

                std::fs::remove_file(&plist_path).map_err(|e| {
                    SystemError::ServiceUninstallFailed(format!(
                        "failed to remove plist {}: {}",
                        plist_path.display(),
                        e
                    ))
                })?;
            }
        }

        Ok(())
    }

    fn install_systemd(&self, config: &ServiceConfig) -> Result<ServiceScope, SystemError> {
        match self.install_systemd_scoped(config, ServiceScope::System) {
            Ok(()) => Ok(ServiceScope::System),
            Err(system_error) => match self.install_systemd_scoped(config, ServiceScope::User) {
                Ok(()) => Ok(ServiceScope::User),
                Err(user_error) => Err(SystemError::ServiceInstallFailed(format!(
                    "systemd install failed: {}; user systemd fallback failed: {}",
                    system_error, user_error
                ))),
            },
        }
    }

    fn user_systemd_unit_dir() -> Result<PathBuf, SystemError> {
        if let Some(path) = std::env::var_os("XDG_CONFIG_HOME") {
            return Ok(PathBuf::from(path).join("systemd").join("user"));
        }
        let home = std::env::var_os("HOME").ok_or_else(|| {
            SystemError::ServiceInstallFailed(
                "HOME is required for user systemd fallback".to_string(),
            )
        })?;
        Ok(PathBuf::from(home)
            .join(".config")
            .join("systemd")
            .join("user"))
    }

    fn systemd_unit_path(
        &self,
        service_name: &str,
        scope: ServiceScope,
    ) -> Result<PathBuf, SystemError> {
        match scope {
            ServiceScope::System => Ok(PathBuf::from(format!(
                "/etc/systemd/system/{}.service",
                service_name
            ))),
            ServiceScope::User => {
                Ok(Self::user_systemd_unit_dir()?.join(format!("{}.service", service_name)))
            }
        }
    }

    fn systemctl_command(scope: ServiceScope) -> Command {
        let mut command = Command::new("systemctl");
        if scope == ServiceScope::User {
            command.arg("--user");
        }
        command
    }

    fn install_systemd_scoped(
        &self,
        config: &ServiceConfig,
        scope: ServiceScope,
    ) -> Result<(), SystemError> {
        let unit_content = self.generate_systemd_unit_for_scope(config, scope);
        let unit_path = self.systemd_unit_path(&config.service_name, scope)?;
        if let Some(parent) = unit_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&unit_path, unit_content).map_err(|e| {
            SystemError::ServiceInstallFailed(format!(
                "failed to write unit to {}: {}",
                unit_path.display(),
                e
            ))
        })?;

        let reload_output = Self::systemctl_command(scope)
            .args(["daemon-reload"])
            .output();
        match reload_output {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let _ = std::fs::remove_file(&unit_path);
                return Err(SystemError::ServiceInstallFailed(format!(
                    "systemctl daemon-reload failed for {:?} service: {}",
                    scope,
                    stderr.trim()
                )));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&unit_path);
                return Err(SystemError::ServiceInstallFailed(format!(
                    "systemctl execution failed for {:?} service: {}",
                    scope, e
                )));
            }
        }

        let enable_output = Self::systemctl_command(scope)
            .args(["enable"])
            .arg(&unit_path)
            .output();
        match enable_output {
            Ok(out) if out.status.success() => Ok(()),
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let _ = std::fs::remove_file(&unit_path);
                Err(SystemError::ServiceInstallFailed(format!(
                    "systemctl enable failed for {:?} service: {}",
                    scope,
                    stderr.trim()
                )))
            }
            Err(e) => {
                let _ = std::fs::remove_file(&unit_path);
                Err(SystemError::ServiceInstallFailed(format!(
                    "systemctl execution failed for {:?} service: {}",
                    scope, e
                )))
            }
        }
    }

    fn uninstall_systemd(
        &self,
        service_name: &str,
        scope: ServiceScope,
    ) -> Result<(), SystemError> {
        let unit_path = self.systemd_unit_path(service_name, scope)?;

        let stop_output = Self::systemctl_command(scope)
            .args(["stop", service_name])
            .output()
            .map_err(|e| {
                SystemError::ServiceUninstallFailed(format!("systemctl stop failed: {}", e))
            })?;
        if !stop_output.status.success() {
            let stderr = String::from_utf8_lossy(&stop_output.stderr);
            return Err(SystemError::ServiceUninstallFailed(format!(
                "systemctl stop failed for {:?} service: {}",
                scope,
                stderr.trim()
            )));
        }

        let disable_output = Self::systemctl_command(scope)
            .args(["disable", service_name])
            .output()
            .map_err(|e| {
                SystemError::ServiceUninstallFailed(format!("systemctl disable failed: {}", e))
            })?;
        if !disable_output.status.success() {
            let stderr = String::from_utf8_lossy(&disable_output.stderr);
            return Err(SystemError::ServiceUninstallFailed(format!(
                "systemctl disable failed for {:?} service: {}",
                scope,
                stderr.trim()
            )));
        }

        if Path::new(&unit_path).exists() {
            std::fs::remove_file(&unit_path).map_err(|e| {
                SystemError::ServiceUninstallFailed(format!(
                    "failed to remove unit {}: {}",
                    unit_path.display(),
                    e
                ))
            })?;
        }

        let _ = Self::systemctl_command(scope)
            .args(["daemon-reload"])
            .output();

        Ok(())
    }

    fn install_windows_service(&self, config: &ServiceConfig) -> Result<ServiceScope, SystemError> {
        let bin_path = format!("{} {}", config.executable_path, config.arguments.join(" "));
        let output = Command::new("sc")
            .args([
                "create",
                &config.service_name,
                "binPath=",
                &bin_path,
                "DisplayName=",
                &config.display_name,
                "start=",
                if config.auto_start { "auto" } else { "demand" },
            ])
            .output()
            .map_err(|e| SystemError::ServiceInstallFailed(format!("sc create failed: {}", e)))?;
        if !output.status.success() {
            return Err(SystemError::ServiceInstallFailed(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }
        Ok(ServiceScope::System)
    }

    fn uninstall_windows_service(&self, service_name: &str) -> Result<(), SystemError> {
        let _ = Command::new("sc").args(["stop", service_name]).output();
        let output = Command::new("sc")
            .args(["delete", service_name])
            .output()
            .map_err(|e| SystemError::ServiceUninstallFailed(format!("sc delete failed: {}", e)))?;
        if !output.status.success() {
            return Err(SystemError::ServiceUninstallFailed(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }
        Ok(())
    }

    pub fn save_state(&self) -> Result<(), SystemError> {
        std::fs::create_dir_all(&self.storage_path)?;
        let data = serde_json::to_string_pretty(&self.state)?;
        std::fs::write(self.state_path(), data)?;
        Ok(())
    }

    pub fn load_state(&mut self) -> Result<(), SystemError> {
        let path = self.state_path();
        if path.exists() {
            let data = std::fs::read_to_string(&path)?;
            self.state = serde_json::from_str(&data)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_service_config_for_agentx() {
        let config = ServiceConfig::for_agentx("/home/user/.agentx", "/usr/local/bin/agentx");
        assert_eq!(config.service_name, "com.agentnet.agentx");
        assert!(config.auto_start);
        assert!(config.restart_on_failure);
        assert_eq!(config.arguments[0], "run-daemon");
        assert!(config.arguments.contains(&"--restart-policy".to_string()));
        assert!(config.arguments.contains(&"on_failure".to_string()));
        assert!(!config.arguments.contains(&"start".to_string()));
    }

    #[test]
    fn test_service_info_defaults_to_system_scope() {
        let data = serde_json::json!({
            "service_name": "com.agentnet.agentx",
            "status": "installed",
            "pid": null,
            "installed_at": null,
            "started_at": null,
            "restart_count": 0,
            "platform": "linux"
        });
        let info: ServiceInfo = serde_json::from_value(data).unwrap();
        assert_eq!(info.scope, ServiceScope::System);
    }

    #[test]
    fn test_user_systemd_unit_path_uses_xdg_config_home() {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("XDG_CONFIG_HOME", dir.path());
        let sys = SystemIntegration::new(dir.path().join("agentx-system"));
        let path = sys
            .systemd_unit_path("com.agentnet.agentx", ServiceScope::User)
            .unwrap();
        assert!(path.starts_with(dir.path()));
        assert!(path.ends_with("systemd/user/com.agentnet.agentx.service"));
        std::env::remove_var("XDG_CONFIG_HOME");
    }

    #[test]
    fn test_user_systemd_unit_omits_system_user_and_targets_default() {
        let dir = tempfile::tempdir().unwrap();
        let sys = SystemIntegration::new(dir.path().to_path_buf());
        let config = ServiceConfig::for_agentx("/tmp/agentx", "/usr/local/bin/agentx");
        let unit = sys.generate_systemd_unit_for_scope(&config, ServiceScope::User);
        assert!(!unit.contains("User="));
        assert!(unit.contains("WantedBy=default.target"));
    }

    #[test]
    fn test_systemd_command_uses_user_scope() {
        let program = SystemIntegration::systemctl_command(ServiceScope::User);
        let args: Vec<_> = program.get_args().collect();
        assert!(args.iter().any(|arg| arg.to_string_lossy() == "--user"));
    }

    #[test]
    fn test_system_launchd_uninstall_checks_legacy_launchagents_path() {
        let paths = [
            SystemIntegration::system_launchd_plist_path("com.agentnet.agentx"),
            SystemIntegration::legacy_launchd_agents_path("com.agentnet.agentx"),
        ];
        assert!(paths[0].ends_with("LaunchDaemons/com.agentnet.agentx.plist"));
        assert!(paths[1].ends_with("LaunchAgents/com.agentnet.agentx.plist"));
    }

    #[test]
    fn test_uninstall_service_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let mut sys = SystemIntegration::new(dir.path().to_path_buf());
        let result = sys.uninstall_service();
        assert!(result.is_err());
    }

    #[test]
    fn test_auto_start() {
        let dir = tempfile::tempdir().unwrap();
        let mut sys = SystemIntegration::new(dir.path().to_path_buf());
        let config = ServiceConfig::for_agentx("/tmp/agentx", "/usr/local/bin/agentx");
        sys.enable_auto_start(&config).unwrap();
        assert!(sys.state.auto_start.enabled);

        sys.disable_auto_start().unwrap();
        assert!(!sys.state.auto_start.enabled);
    }

    #[test]
    fn test_tray_config() {
        let dir = tempfile::tempdir().unwrap();
        let mut sys = SystemIntegration::new(dir.path().to_path_buf());
        let mut tray = TrayConfig::default();
        tray.tooltip = "My Agent".to_string();
        sys.configure_tray(tray).unwrap();
        assert_eq!(sys.state.tray.tooltip, "My Agent");
    }

    #[test]
    fn test_generate_launchd_plist() {
        let dir = tempfile::tempdir().unwrap();
        let sys = SystemIntegration::new(dir.path().to_path_buf());
        let config = ServiceConfig::for_agentx("/tmp/agentx", "/usr/local/bin/agentx");
        let plist = sys.generate_launchd_plist(&config);
        assert!(plist.contains("com.agentnet.agentx"));
        assert!(plist.contains("/usr/local/bin/agentx"));
        assert!(plist.contains("<string>run-daemon</string>"));
        assert!(plist.contains("<plist"));
    }

    #[test]
    fn test_generate_systemd_unit() {
        let dir = tempfile::tempdir().unwrap();
        let sys = SystemIntegration::new(dir.path().to_path_buf());
        let config = ServiceConfig::for_agentx("/tmp/agentx", "/usr/local/bin/agentx");
        let unit = sys.generate_systemd_unit(&config);
        assert!(unit.contains("[Unit]"));
        assert!(unit.contains("[Service]"));
        assert!(unit.contains("agentx"));
        assert!(
            unit.contains("ExecStart=/usr/local/bin/agentx run-daemon --restart-policy on_failure")
        );
    }

    #[test]
    fn test_state_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();

        {
            let mut sys = SystemIntegration::new(path.clone());
            sys.state.service = Some(ServiceInfo {
                service_name: "com.agentnet.agentx".to_string(),
                status: ServiceStatus::Installed,
                pid: None,
                installed_at: Some(Utc::now()),
                started_at: None,
                restart_count: 0,
                platform: OsPlatform::current(),
                scope: ServiceScope::User,
            });
            sys.save_state().unwrap();
        }

        let mut sys2 = SystemIntegration::new(path);
        sys2.load_state().unwrap();
        assert!(sys2.state.service.is_some());
    }

    #[test]
    fn test_os_platform_current() {
        let platform = OsPlatform::current();
        assert!(matches!(
            platform,
            OsPlatform::Linux | OsPlatform::MacOS | OsPlatform::Windows
        ));
    }

    #[test]
    fn test_service_status_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let sys = SystemIntegration::new(dir.path().to_path_buf());
        assert_eq!(sys.service_status(), ServiceStatus::NotInstalled);
    }
}
