//! P0-3 firstboot 配置真落系统
//!
//! 把首配 GUI 收集到的网络 / LLM / 身份配置真正写进运行中的系统并重启生效：
//!   1. 网络：DHCP / 静态 IP / Wi-Fi → 二选一后端：
//!      - NetworkManager keyfile `/etc/NetworkManager/system-connections/agentx-firstboot.nmconnection`
//!       （桌面版 ISO 默认，与 COSMIC 网络托盘一致）；
//!      - systemd-networkd `.network` `/etc/systemd/network/10-agentx.network`
//!        + Wi-Fi 额外写 `/etc/wpa_supplicant/wpa_supplicant-<iface>.conf`（headless/server）。
//!      后端由 `AGENTX_NETWORK_BACKEND` 环境变量或构造参数选择。
//!   1b. 时区：`/etc/localtime` 软链 + `/etc/timezone` + timedatectl（best-effort）。
//!   0. 区域格式 + 键盘布局（I-1/I-2）：/etc/locale.conf + /etc/vconsole.conf + X11 keymap +
//!      localectl set-locale/set-keymap/set-x11-keymap + locale-gen。
//!   2. LLM：`AGENTX_HOME/llm.json`（复用 config::write_llm_json，原子 0600）。
//!   3. 持久化：`AGENTX_HOME/firstboot.json` 供 daemon 读首配快照。
//!   4. 身份激活：走 agent_id::bootstrap_agent_id（issue）→ registration::register_with_agin_async
//!      （register）真注册，失败明确返回，不静默。
//!   5. apply_all：编排上述所有步骤，逐步返回结构化结果（每步成功/失败）。
//!
//! ## 设计要点
//! - **纯后端逻辑**，不反向依赖 GUI（agentx-interaction）的 `FirstbootState`。GUI 侧把收集到的
//!   状态转成本模块的 plain struct（[`FirstbootApplyInput`]）后调用，转换在 shell 调用方做。
//!   字段映射见 [`FirstbootApplyInput`] 文档。
//! - systemctl / systemd-networkd 重载用 `std::process` shell out（机制复用 Path B systemd 底座）。
//! - **dry-run**：env `AGENTX_INSTALL_DRY_RUN=1` 或构造 [`FirstbootApplier::new_dry_run`]，
//!   不写真实系统路径（写到入参提供的临时根目录 + 记录 systemctl 命令而不执行），供测试 / CI。
//!
//! ## AGENTX_HOME 锚点（P0-0）
//! 镜像版固定 `AGENTX_HOME = /opt/agentx`。LLM / firstboot 配置都落在该 home 下。
//!
//! ## shell 接线（供后续 P0-2/P0-3 接线方实现，本模块只暴露 API）
//! firstboot GUI 状态机 `FirstbootState::apply(...)` 返回 `true`（step == Done）时，shell 应：
//!   1. 把 `FirstbootState` 转成 [`FirstbootApplyInput`]（字段映射见下）。
//!   2. 调 [`FirstbootApplier::apply_all`]（身份激活是网络动作，建议放后台线程，避免阻塞渲染循环；
//!      与 P0-4 对话 async 同一 spawn 模式）。
//!   3. 据 [`ApplyReport::ok()`] 决定：成功 → 提示「配置已生效，重启进入主界面」并触发 systemd
//!      切换（卸载 firstboot.service → 启动 agent daemon.service，见 §systemd 集成）；失败 →
//!      把每步 [`StepOutcome`] 的 error 回灌 UI 让用户重试。
//!
//! ### FirstbootState → FirstbootApplyInput 字段映射（shell 调用方负责转换）
//! - `NetworkConfig::Dhcp`                     → `NetworkInput::Dhcp`
//! - `NetworkConfig::Static{ip,prefix_len,gateway,dns}` → `NetworkInput::Static{..}`（同名字段）
//! - `NetworkConfig::Wifi{ssid,password}`      → `NetworkInput::Wifi{ssid,password}`（C-2 已支持：
//!                                               NetworkManager keyfile / systemd-networkd + wpa_supplicant
//!                                               双后端，由 backend 选择）
//! - `LlmConfig::RemoteApi{base_url,api_key,model_id}` → `LlmInput::Remote{..}`（model_id→model）
//! - `LlmConfig::LocalModel{model_path}`       → `LlmInput::Local{model_path}`（base_url=本地占位）
//! - `LlmConfig::SkipForNow`                   → `LlmInput::Skip`
//! - `IdentityConfig::RegisterOnline{agin_endpoint,operator_credential}` → `IdentityInput::Register{..}`
//! - `IdentityConfig::OfflineMode`             → `IdentityInput::Offline`
//! - `TimezoneConfig{tz}`                      → `TimezoneInput{tz}`
//! - `i18n::Locale`                            → `LocaleInput::from_language`
//!
//! ### systemd 集成（P0-0 资产 + 接线方实现，本模块不写 unit 文件）
//! firstboot done 后切换由 systemd 编排（Path B 不重造）：
//!   - `firstboot.service`（live/首启 oneshot 跑 GUI 首配）`ExecStartPost` 或 shell 收尾调
//!     `systemctl disable --now firstboot.service` 卸载首配门。
//!   - `systemctl enable --now agentx-daemon.service` 拉起主 agent daemon（读 AGENTX_HOME 配置 +
//!     llm.json + firstboot.json）。
//!   - 网络立即生效：本模块 apply 时已 `systemctl restart systemd-networkd`，无需等重启；
//!     daemon 切换可不重启整机（仅切 service），也可由 Complete 页触发 reboot（P0-5 reboot wrapper）。

use std::path::{Path, PathBuf};

use crate::agent_id::{self, SelfRegisterOutcome};
use crate::config::write_llm_json;
use crate::registration::{RegistrationFlow, RegistrationResult};
use agentx_soul::model_access::client::{LlmEndpoint, LlmProtocol};

// ─── AGENTX_HOME 锚点 ─────────────────────────────────────────────────────────

/// 镜像版固定 AGENTX_HOME（P0-0）。
pub const AGENTX_HOME_DEFAULT: &str = "/opt/agentx";

/// systemd-networkd 配置目录（真实系统路径）。
pub const SYSTEMD_NETWORK_DIR: &str = "/etc/systemd/network";

/// wpa_supplicant 配置目录（真实系统路径·Wi-Fi 认证）。
/// 文件名约定 `wpa_supplicant-wlan0.conf`，被 `wpa_supplicant@wlan0.service` 读取。
pub const WPA_SUPPLICANT_DIR: &str = "/etc/wpa_supplicant";

/// 镜像版默认无线网卡接口名（绑定 wpa_supplicant@<iface> 模板单元）。
/// 镜像 systemd 预测命名通常为 wlan0（无 udev 改名规则时）。
pub const DEFAULT_WIFI_INTERFACE: &str = "wlan0";

/// 系统 zoneinfo 数据库目录（真实系统路径）。
pub const ZONEINFO_DIR: &str = "/usr/share/zoneinfo";

/// /etc/localtime 软链路径（真实系统路径）。
pub const LOCALTIME_PATH: &str = "/etc/localtime";

/// /etc/timezone 明文路径（Debian 系记录时区名·debootstrap 镜像有此约定）。
pub const ETC_TIMEZONE_PATH: &str = "/etc/timezone";

/// 系统级 locale 配置文件（systemd `localectl set-locale` 写入·LANG / LC_* 来源）。
pub const ETC_LOCALE_CONF: &str = "/etc/locale.conf";

/// 虚拟控制台键盘布局配置（systemd `localectl set-keymap` 写入·KEYMAP=）。
pub const ETC_VCONSOLE_CONF: &str = "/etc/vconsole.conf";

/// X11 / Wayland 键盘布局配置目录（`localectl set-x11-keymap` 写入 00-keyboard.conf）。
pub const X11_KEYBOARD_CONF_DIR: &str = "/etc/X11/xorg.conf.d";

/// X11 键盘布局配置文件名。
pub const X11_KEYBOARD_CONF_FILE: &str = "00-keyboard.conf";

/// firstboot 配置快照文件名（落 AGENTX_HOME 下供 daemon 读）。
pub const FIRSTBOOT_SNAPSHOT_FILE: &str = "firstboot.json";

/// NetworkManager 系统连接配置目录（真实系统路径·桌面版默认后端）。
pub const NM_SYSTEM_CONNECTIONS_DIR: &str = "/etc/NetworkManager/system-connections";

/// NetworkManager 连接文件名（固定 id + uuid，firstboot / daemon 只维护这一条）。
pub const NM_CONNECTION_FILE: &str = "agentx-firstboot.nmconnection";

// ─── 输入契约（product-agentx 侧 plain struct，不依赖 GUI 类型）──────────────

/// 网络配置输入（GUI NetworkConfig → 该枚举，由 shell 转换）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum NetworkInput {
    /// 自动 DHCP。
    Dhcp,
    /// 静态 IPv4/IPv6。
    Static {
        ip: String,
        prefix_len: u8,
        gateway: String,
        /// DNS 服务器列表（可空）。
        dns: Vec<String>,
    },
    /// 无线 Wi-Fi（SSID + 密码·DHCP 取址）。
    /// 落系统经 wpa_supplicant（认证）+ systemd-networkd（DHCP 取址·贴现有 networkd 栈）。
    Wifi {
        ssid: String,
        /// 密码留空 = 开放网络（无加密）。
        #[serde(default)]
        password: String,
    },
}

impl Default for NetworkInput {
    fn default() -> Self {
        NetworkInput::Dhcp
    }
}

/// LLM 配置输入（GUI LlmConfig → 该枚举）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum LlmInput {
    /// 远端 OpenAI 兼容 API。
    Remote {
        base_url: String,
        api_key: String,
        /// 模型 ID，留空由 daemon 选默认。
        model: String,
    },
    /// 本地模型文件（GGUF/ONNX 路径）；以本地 OpenAI 兼容服务地址写 llm.json。
    Local {
        model_path: String,
        /// 本地推理服务地址（如 llama.cpp server）；缺省 http://127.0.0.1:8080。
        #[serde(default)]
        base_url: Option<String>,
    },
    /// 跳过（离线 / LLM 降级）——不写 llm.json。
    Skip,
}

impl Default for LlmInput {
    fn default() -> Self {
        LlmInput::Skip
    }
}

/// 身份激活输入（GUI IdentityConfig → 该枚举）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum IdentityInput {
    /// 向 AgentNet 树根注册（issue→register）。
    Register {
        /// AGIN issue + register 的 base_url（如 https://www.aiagentnet.cloud）。
        agin_endpoint: String,
        /// operator 凭据（写 firstboot 快照供审计，不入日志）。
        #[serde(default)]
        operator_credential: String,
        /// agent 显示名（缺省派生）。
        #[serde(default)]
        agent_name: Option<String>,
    },
    /// 离线模式，不注册。
    Offline,
}

impl Default for IdentityInput {
    fn default() -> Self {
        IdentityInput::Offline
    }
}

/// 时区配置输入（GUI TimezoneConfig → 该 struct）。IANA tz 标识（如 "Asia/Shanghai"）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TimezoneInput {
    pub tz: String,
}

impl Default for TimezoneInput {
    fn default() -> Self {
        // 与 GUI 默认一致（Asia/Shanghai）。
        TimezoneInput { tz: "Asia/Shanghai".to_string() }
    }
}

/// 键盘布局 + 区域格式配置输入（GUI Locale → 该 struct，由 shell 转换）。
///
/// 首配语言选择联动：选「简体中文」→ `locale=zh_CN.UTF-8` + `keymap=cn`；
/// 选「English」→ `locale=en_US.UTF-8` + `keymap=us`。两个字段独立可被 GUI 单独覆盖
/// （为后续「语言选中文但键盘用美式」这类组合留口子，本版默认按语言联动）。
///
/// 落系统三处（systemd localectl 语义）：
///   - `LC_*` / `LANG`（区域格式：日期/货币/数字·财税办公套件需正确本地格式）→ /etc/locale.conf
///   - 虚拟控制台键盘布局（KEYMAP=）→ /etc/vconsole.conf
///   - 图形会话键盘布局（XkbLayout）→ /etc/X11/xorg.conf.d/00-keyboard.conf
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LocaleInput {
    /// 系统 locale（如 "zh_CN.UTF-8" / "en_US.UTF-8"）；写 LANG + 全部 LC_*。
    pub locale: String,
    /// 控制台 / X11 键盘布局代码（如 "cn" / "us"）；同时写 vconsole KEYMAP 与 X11 XkbLayout。
    pub keymap: String,
}

impl Default for LocaleInput {
    fn default() -> Self {
        // 首版默认主语言简体中文（与 i18n::Locale::ZhCn 一致）。
        LocaleInput {
            locale: "zh_CN.UTF-8".to_string(),
            keymap: "cn".to_string(),
        }
    }
}

impl LocaleInput {
    /// 从界面语言代码联动出区域 locale + 键盘布局（语言选择 → 默认区域/键盘）。
    ///
    /// `language` 取 i18n 语言标识：`"zh-CN"` → 简体中文；`"en"` → English；
    /// 其它未知值兜底简体中文（绝不 panic·与 i18n::Locale 越界兜底一致）。
    pub fn from_language(language: &str) -> Self {
        match language {
            "en" | "en-US" | "en_US" => LocaleInput {
                locale: "en_US.UTF-8".to_string(),
                keymap: "us".to_string(),
            },
            // zh-CN 及未知值默认简体中文。
            _ => LocaleInput::default(),
        }
    }
}

/// office gating 凭据输入（首配激活时写 /etc/agentx/eos.env，由 agentx-daemon.service 加载）。
///
/// 对应 agentx-daemon.service 的 EnvironmentFile=-/etc/agentx/eos.env 机制：
///   - AX_ORG_ID — 企业组织号（树根→EOS 一次性发放）
///   - OFFICE_INSTANCE_FINGERPRINT_HASH — 部署指纹哈希（compute_deployment_fingerprint() 生成）
///   - EOS_AUTH_KEY — gating HMAC 密钥（backend provisioning 签发）
///   - OFFICE_EOS_THIN_HMAC_KEY_ID — per-instance key_id（provisioning 返回·覆盖 daemon 默认值）
///
/// ## 激活流程 A（新 provision 路径）
/// firstboot GUI 收集 `activation_token`（用户输入的许可证 token）→ 存入此字段 →
/// apply_all 第5步：POST /eos/thin/v1/provision → 返回 {key_id, secret} →
/// 写 eos.env（HMAC_SECRET + HMAC_KEY_ID 二者都落盘·不再需要 office_gating_secret_for_env）。
///
/// ## 激活流程 B（offline license 路径）
/// firstboot GUI 收集 `offline_license`（完整 offline license 串·BASE32 格式）→
/// apply_all 第5步：本地验签（OfficePublicKeySet·无网络）→ 写 /etc/agentx/office/license.dat（0600）。
/// **此路径优先于 provision 路径**；两者均 Some 时走 offline。
/// office-suite-api 启动时读 license.dat 喂 gating 客户端。
///
/// 🔴 activation_token / offline_license / office_gating_secret_for_env 来源 = 运行期用户输入/provisioning 签发；
///    禁止硬编到源码/ISO/单测；None 时跳过 provision（fail-closed：gating 客户端无密钥被拒）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct OfficeGatingInput {
    /// 企业组织号（activation 时由 EOS 返回·或由 GUI 录入）。
    /// None = 无组织（免费/个人·跳过写 eos.env）。
    #[serde(default)]
    pub organization_id: Option<String>,
    /// 许可证激活 token（x-agentnet-activation-token·绑定 org·首配 GUI 收集·运行期注入·不进源码）。
    /// Some → 触发 provision 调用铸 per-instance 凭证；None = 跳过（无企业许可/个人路径）。
    /// 🔴 禁止硬编：GUI 运行期收集后传入，不进 ISO，不进单测。
    #[serde(default)]
    pub activation_token: Option<String>,
    /// per-instance office gating HMAC 密钥（旧兜底字段·provision 成功时由 apply_all 覆盖·
    /// 建议新路径只填 activation_token，此字段保留向后兼容旧快照 + 手动覆盖场景）。
    /// 🔴 禁止硬编：运行期注入·不进源码·不进 ISO·不进单测。
    #[serde(default)]
    pub office_gating_secret_for_env: Option<String>,
    /// 离线 license 串（BASE32 格式·完整 offline license·含 Ed25519 签名）。
    ///
    /// Some → **优先于** activation_token：apply_all 第5步本地验签
    /// （OfficePublicKeySet::load_from_json）→ 写 /etc/agentx/office/license.dat（0600）。
    /// None → 走原有 EOS provision / org_id 路径（向后兼容·不改变）。
    /// 🔴 禁止硬编：运行期注入·不进源码·不进 ISO·不进单测。
    #[serde(default)]
    pub offline_license: Option<String>,
}

/// firstboot 收集到的全量配置（GUI FirstbootState → 该 struct，shell 转换后传入）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FirstbootApplyInput {
    pub network: NetworkInput,
    /// 时区（缺省 = Asia/Shanghai；旧快照无此字段时 serde default 兜底）。
    #[serde(default)]
    pub timezone: TimezoneInput,
    pub llm: LlmInput,
    pub identity: IdentityInput,
    /// 键盘布局 + 区域格式（缺省 = 简体中文联动·向后兼容旧快照）。
    #[serde(default)]
    pub locale: LocaleInput,
    /// office gating 凭据（企业/付费路径·缺省 = 无组织·跳过写 eos.env）。
    /// `#[serde(default)]` 保证旧 JSON 快照（无此字段）反序列化不报错（向后兼容）。
    #[serde(default)]
    pub office_gating: OfficeGatingInput,
}

impl Default for FirstbootApplyInput {
    fn default() -> Self {
        Self {
            network: NetworkInput::default(),
            timezone: TimezoneInput::default(),
            llm: LlmInput::default(),
            identity: IdentityInput::default(),
            locale: LocaleInput::default(),
            office_gating: OfficeGatingInput::default(),
        }
    }
}

// ─── Office Gating Provision（backend 铸 per-instance 凭证）────────────────────

/// POST /eos/thin/v1/provision 返回的 per-instance 凭证。
///
/// `key_id`   = per-instance 唯一 key（如 `office-org0d325-testfppr-bd388144`）；
///              daemon EnvironmentFile 里写入 OFFICE_EOS_THIN_HMAC_KEY_ID 覆盖默认值。
/// `secret`   = 64-hex HMAC 密钥明文（此次 provision 唯一一次可见，不再出现）；
///              落盘 EOS_AUTH_KEY。
/// `plan_id`  = 订阅计划（如 `enterprise_custom`·仅日志/审计用·不写 eos.env）。
#[derive(Debug, Clone, serde::Deserialize)]
struct ProvisionedCredential {
    pub key_id: String,
    pub secret: String,
    #[allow(dead_code)] // plan_id 目前只记日志
    pub plan_id: String,
}

/// 向 EOS gating backend 申请 per-instance HMAC 凭证。
///
/// # 参数
/// - `base_url`          = EOS thin gating 基地址（默认 `https://eos-gating.aiagentnet.cloud`；
///                         可被 env `ROOT_EOS_URL` 覆盖·弃用别名 OFFICE_EOS_THIN_BASE_URL）。
/// - `activation_token`  = 用户在首配 GUI 输入的许可证 token（x-agentnet-activation-token 请求头）。
/// - `org`               = 企业组织号。
/// - `fingerprint`       = 部署指纹哈希（`compute_deployment_fingerprint()` 生成）。
///
/// # 成功路径
/// 返回 `Ok(ProvisionedCredential{key_id, secret, plan_id})`。
///
/// # 错误路径（fail-closed·调用方不崩 firstboot·只记 error）
/// - 网络超时/连接失败 → `Err("provision network error: ...")`
/// - HTTP 401 → `Err("provision failed: 401 activation_token missing")`
/// - HTTP 403 → `Err("provision failed: 403 activation_invalid")`
/// - 其他非 200 → `Err("provision failed: <status> <body_snippet>")`
/// - JSON 解码失败 → `Err("provision decode error: ...")`
///
/// 🔴 `#[cfg(target_os = "linux")]` 限定不加在此处（函数在 linux-cfg 块外公用·方便单测）；
///    apply_all 里的调用点在 linux-cfg 块内，本机 macOS `cargo check` 看不到调用点 E0063 风险。
async fn provision_office_credential(
    base_url: &str,
    activation_token: &str,
    org: &str,
    fingerprint: &str,
) -> Result<ProvisionedCredential, String> {
    // reqwest::Client（rustls·无 proxy·10s timeout）与 gating_client.rs 同范式。
    let client = reqwest::Client::builder()
        .use_rustls_tls()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("provision client build failed: {e}"))?;

    let url = format!("{base_url}/eos/thin/v1/provision");
    let body = serde_json::json!({
        "organization_id": org,
        "deployment_fingerprint_hash": fingerprint,
    });

    let resp = client
        .post(&url)
        .header("x-agentnet-activation-token", activation_token)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("provision network error: {e}"))?;

    let status = resp.status();
    if !status.is_success() {
        // 读取 body 前 200 字节作诊断信息，避免截断过大响应。
        let body_snippet = resp
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(200)
            .collect::<String>();
        return Err(format!("provision failed: {status} {body_snippet}"));
    }

    let cred: ProvisionedCredential = resp
        .json()
        .await
        .map_err(|e| format!("provision decode error: {e}"))?;

    Ok(cred)
}

// ─── 结果契约 ────────────────────────────────────────────────────────────────

/// 单步执行结果。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StepOutcome {
    /// 步骤名（locale / network / timezone / llm / persist / identity）。
    pub step: String,
    pub success: bool,
    /// 失败原因（成功为 None）；身份激活失败把注册失败语义带出，绝不静默。
    pub error: Option<String>,
    /// 该步写入/影响的路径或端点（审计 / UI 展示）。
    pub detail: Option<String>,
}

impl StepOutcome {
    fn ok(step: &str, detail: Option<String>) -> Self {
        Self { step: step.to_string(), success: true, error: None, detail }
    }
    fn fail(step: &str, error: impl Into<String>, detail: Option<String>) -> Self {
        Self {
            step: step.to_string(),
            success: false,
            error: Some(error.into()),
            detail,
        }
    }
}

/// apply_all 编排报告。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ApplyReport {
    pub steps: Vec<StepOutcome>,
    /// 是否 dry-run（写临时根 + 记 systemctl 命令不执行）。
    pub dry_run: bool,
    /// dry-run 下记录的 systemctl/localectl 等命令（真实执行模式为空）。
    pub recorded_commands: Vec<String>,
}

impl ApplyReport {
    /// 全部关键步骤成功才算整体成功。
    /// 注：LLM Skip / Identity Offline 是「成功跳过」，不计失败。
    pub fn ok(&self) -> bool {
        self.steps.iter().all(|s| s.success)
    }
}

// ─── 网络后端选择 ────────────────────────────────────────────────────────────

/// firstboot 网络落系统使用的后端。
///
/// 桌面版 ISO 默认用 NetworkManager（COSMIC 顶栏网络 applet 后端·Wi-Fi/有线托盘一致）。
/// headless / server 路径可显式选 [`NetworkBackend::SystemdNetworkd`]（systemd-networkd + wpa_supplicant）。
/// 两者二选一，同时启用会抢网卡，禁止混跑。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkBackend {
    /// NetworkManager keyfile 路径（桌面版默认）。
    #[default]
    NetworkManager,
    /// systemd-networkd .network 路径（headless/server 默认）。
    SystemdNetworkd,
}

impl NetworkBackend {
    /// 从环境变量 `AGENTX_NETWORK_BACKEND` 解析；缺省/未知值 = `SystemdNetworkd`
    ///（保持历史行为向后兼容）。桌面版 ISO 应显式设置 `AGENTX_NETWORK_BACKEND=network_manager`
    /// 或调用 `new_with_backend(..., NetworkBackend::NetworkManager)`。
    pub fn from_env() -> Self {
        match std::env::var("AGENTX_NETWORK_BACKEND").unwrap_or_default().as_str() {
            "network_manager" | "network-manager" | "nm" => NetworkBackend::NetworkManager,
            _ => NetworkBackend::SystemdNetworkd,
        }
    }
}

// ─── 错误类型 ────────────────────────────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
pub enum FirstbootApplyError {
    #[error("io error at {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid network config: {0}")]
    InvalidNetwork(String),
    #[error("invalid locale config: {0}")]
    InvalidLocale(String),
}

// ─── Applier ─────────────────────────────────────────────────────────────────

/// firstboot 配置落系统执行器。
pub struct FirstbootApplier {
    /// AGENTX_HOME（llm.json / firstboot.json 落点）。真实模式 = /opt/agentx；dry-run = 临时根/home。
    home: PathBuf,
    /// 网络后端（NetworkManager / systemd-networkd）。
    network_backend: NetworkBackend,
    /// systemd-networkd 配置目录。真实模式 = /etc/systemd/network；dry-run = 临时根下镜像。
    network_dir: PathBuf,
    /// NetworkManager 系统连接配置目录。真实模式 = /etc/NetworkManager/system-connections；dry-run = 临时根下镜像。
    nm_connections_dir: PathBuf,
    /// wpa_supplicant 配置目录。真实模式 = /etc/wpa_supplicant；dry-run = 临时根下镜像。
    wpa_dir: PathBuf,
    /// 无线网卡接口名（绑定 wpa_supplicant@<iface> / NetworkManager [wifi] interface）。
    wifi_interface: String,
    /// 系统根（时区 zoneinfo / localtime / etc/timezone 锚点）。真实模式 = "/"；dry-run = 临时根。
    sys_root: PathBuf,
    /// `/etc` 根（locale.conf / vconsole.conf / X11 keymap 落点）。真实模式 = /etc；dry-run = 临时根/etc。
    etc_dir: PathBuf,
    dry_run: bool,
    recorded_commands: Vec<String>,
}

impl FirstbootApplier {
    /// 真实系统执行器：home=/opt/agentx（或入参覆盖），network_dir=/etc/systemd/network。
    /// `home` 传 None 时优先读 env AGENTX_HOME，再 fallback AGENTX_HOME_DEFAULT。
    pub fn new(home: Option<PathBuf>) -> Self {
        let dry_run = std::env::var("AGENTX_INSTALL_DRY_RUN")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let home = home.unwrap_or_else(|| {
            std::env::var("AGENTX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from(AGENTX_HOME_DEFAULT))
        });
        Self {
            home,
            network_backend: NetworkBackend::from_env(),
            network_dir: PathBuf::from(SYSTEMD_NETWORK_DIR),
            nm_connections_dir: PathBuf::from(NM_SYSTEM_CONNECTIONS_DIR),
            wpa_dir: PathBuf::from(WPA_SUPPLICANT_DIR),
            wifi_interface: DEFAULT_WIFI_INTERFACE.to_string(),
            sys_root: PathBuf::from("/"),
            etc_dir: PathBuf::from("/etc"),
            dry_run,
            recorded_commands: Vec::new(),
        }
    }

    /// 显式指定网络后端构造（供桌面/headless 调用方或测试选择 backend）。
    pub fn new_with_backend(home: Option<PathBuf>, backend: NetworkBackend) -> Self {
        let mut s = Self::new(home);
        s.network_backend = backend;
        s
    }

    /// dry-run 执行器：所有写入落到 `root` 下镜像路径（root/agentx-home、root/etc/systemd/network、
    /// root/etc/NetworkManager/system-connections、root/etc/locale.conf 等），
    /// systemctl/localectl/nmcli 命令只记录不执行。供测试 / CI
    /// （AGENTX_INSTALL_DRY_RUN 语义）。
    pub fn new_dry_run(root: &Path) -> Self {
        Self {
            home: root.join("agentx-home"),
            network_backend: NetworkBackend::from_env(),
            network_dir: root.join("etc/systemd/network"),
            nm_connections_dir: root.join("etc/NetworkManager/system-connections"),
            wpa_dir: root.join("etc/wpa_supplicant"),
            wifi_interface: DEFAULT_WIFI_INTERFACE.to_string(),
            sys_root: root.to_path_buf(),
            etc_dir: root.join("etc"),
            dry_run: true,
            recorded_commands: Vec::new(),
        }
    }

    /// dry-run + 显式指定网络后端。
    pub fn new_dry_run_with_backend(root: &Path, backend: NetworkBackend) -> Self {
        let mut s = Self::new_dry_run(root);
        s.network_backend = backend;
        s
    }

    pub fn is_dry_run(&self) -> bool {
        self.dry_run
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn network_dir(&self) -> &Path {
        &self.network_dir
    }

    pub fn nm_connections_dir(&self) -> &Path {
        &self.nm_connections_dir
    }

    pub fn wpa_dir(&self) -> &Path {
        &self.wpa_dir
    }

    pub fn wifi_interface(&self) -> &str {
        &self.wifi_interface
    }

    pub fn network_backend(&self) -> NetworkBackend {
        self.network_backend
    }

    pub fn sys_root(&self) -> &Path {
        &self.sys_root
    }

    pub fn etc_dir(&self) -> &Path {
        &self.etc_dir
    }

    pub fn recorded_commands(&self) -> &[String] {
        &self.recorded_commands
    }

    /// 把绝对系统路径（如 "/etc/localtime"）拼到 sys_root 下。
    /// 真实模式 sys_root="/" → 原路径；dry-run sys_root=临时根 → 临时根下镜像路径。
    fn join_sys_root(&self, abs_path: &str) -> PathBuf {
        let rel = abs_path.trim_start_matches('/');
        self.sys_root.join(rel)
    }

    // ── 0) 区域格式 + 键盘布局（I-1/I-2）──────────────────────────────────────
    //
    // 落系统三处（与 localectl 语义对齐）：
    //   - /etc/locale.conf      → LANG + 全部 LC_*（区域格式：日期/货币/数字，财税办公套件依赖）
    //   - /etc/vconsole.conf    → KEYMAP=（虚拟控制台键盘布局）
    //   - /etc/X11/xorg.conf.d/00-keyboard.conf → XkbLayout（图形会话键盘布局）
    //
    // 同时调用 localectl set-locale / set-keymap / set-x11-keymap 走 systemd 规范路径，
    // 并 `locale-gen` 生成 locale 二进制数据。
    // 返回写入的三个 conf 文件路径（审计 / UI 展示）。
    pub fn write_locale_config(
        &mut self,
        loc: &LocaleInput,
    ) -> Result<Vec<PathBuf>, FirstbootApplyError> {
        let locale = loc.locale.trim();
        let keymap = loc.keymap.trim();
        if locale.is_empty() {
            return Err(FirstbootApplyError::InvalidLocale("locale is empty".into()));
        }
        if keymap.is_empty() {
            return Err(FirstbootApplyError::InvalidLocale("keymap is empty".into()));
        }

        std::fs::create_dir_all(&self.etc_dir).map_err(|e| FirstbootApplyError::Io {
            path: self.etc_dir.display().to_string(),
            source: e,
        })?;

        let mut written = Vec::new();

        // 1) /etc/locale.conf（区域格式·LANG + LC_*）
        let locale_conf = self.etc_dir.join("locale.conf");
        std::fs::write(&locale_conf, render_locale_conf(locale).as_bytes()).map_err(|e| {
            FirstbootApplyError::Io {
                path: locale_conf.display().to_string(),
                source: e,
            }
        })?;
        written.push(locale_conf);

        // 2) /etc/vconsole.conf（控制台键盘布局）
        let vconsole_conf = self.etc_dir.join("vconsole.conf");
        std::fs::write(&vconsole_conf, render_vconsole_conf(keymap).as_bytes()).map_err(|e| {
            FirstbootApplyError::Io {
                path: vconsole_conf.display().to_string(),
                source: e,
            }
        })?;
        written.push(vconsole_conf);

        // 3) /etc/X11/xorg.conf.d/00-keyboard.conf（图形会话键盘布局）
        let x11_dir = self.etc_dir.join("X11/xorg.conf.d");
        std::fs::create_dir_all(&x11_dir).map_err(|e| FirstbootApplyError::Io {
            path: x11_dir.display().to_string(),
            source: e,
        })?;
        let x11_conf = x11_dir.join(X11_KEYBOARD_CONF_FILE);
        std::fs::write(&x11_conf, render_x11_keyboard_conf(keymap).as_bytes()).map_err(|e| {
            FirstbootApplyError::Io {
                path: x11_conf.display().to_string(),
                source: e,
            }
        })?;
        written.push(x11_conf);

        // 走 systemd 规范路径同步生效（dry-run 只记录）：
        self.run_command("localectl", &["set-locale", &format!("LANG={locale}")]);
        self.run_command("localectl", &["set-keymap", keymap]);
        self.run_command("localectl", &["set-x11-keymap", keymap]);
        // locale-gen 需 /etc/locale.gen 列入该 locale；先确保列入再生成（best-effort）。
        self.ensure_locale_gen_listed(locale)?;
        self.run_command("locale-gen", &[]);

        Ok(written)
    }

    /// 确保 `/etc/locale.gen` 列入目标 locale（去掉行首注释 `#`）；不存在则创建追加。
    fn ensure_locale_gen_listed(&self, locale: &str) -> Result<(), FirstbootApplyError> {
        let charmap = locale.rsplit('.').next().unwrap_or("UTF-8");
        let gen_line = format!("{locale} {charmap}");
        let path = self.etc_dir.join("locale.gen");

        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        let already = existing.lines().any(|l| {
            let t = l.trim();
            !t.starts_with('#') && t.starts_with(locale)
        });
        if already {
            return Ok(());
        }

        let mut out = String::new();
        let mut uncommented = false;
        for line in existing.lines() {
            let t = line.trim_start();
            if !uncommented && t.starts_with('#') && t.trim_start_matches('#').trim().starts_with(locale)
            {
                out.push_str(&gen_line);
                out.push('\n');
                uncommented = true;
            } else {
                out.push_str(line);
                out.push('\n');
            }
        }
        if !uncommented {
            out.push_str(&gen_line);
            out.push('\n');
        }
        std::fs::write(&path, out.as_bytes()).map_err(|e| FirstbootApplyError::Io {
            path: path.display().to_string(),
            source: e,
        })?;
        Ok(())
    }

    // ── 1) 网络 ──────────────────────────────────────────────────────────────

    /// 写网络配置到底层后端：
    /// - [`NetworkBackend::SystemdNetworkd`]：`<network_dir>/10-agentx.network` + Wi-Fi 额外写
    ///   `<wpa_dir>/wpa_supplicant-<iface>.conf` 并启用 `wpa_supplicant@<iface>`。
    /// - [`NetworkBackend::NetworkManager`]：写 `/etc/NetworkManager/system-connections/agentx-firstboot.nmconnection`
    ///   keyfile（覆盖式·固定 uuid），然后 `nmcli con reload` + `nmcli con up` 立即生效。
    ///
    /// 桌面版 ISO 默认 NetworkManager（与 COSMIC 网络托盘一致）；headless/server 可调环境变量
    /// `AGENTX_NETWORK_BACKEND=systemd_networkd` 或构造 `new_with_backend`。
    pub fn write_network_config(
        &mut self,
        net: &NetworkInput,
    ) -> Result<PathBuf, FirstbootApplyError> {
        match self.network_backend {
            NetworkBackend::SystemdNetworkd => self.write_networkd_config(net),
            NetworkBackend::NetworkManager => self.write_nm_config(net),
        }
    }

    /// systemd-networkd 路径实现。
    fn write_networkd_config(
        &mut self,
        net: &NetworkInput,
    ) -> Result<PathBuf, FirstbootApplyError> {
        // Wi-Fi：先写 wpa_supplicant.conf + enable wpa_supplicant@<iface>（认证底座）。
        if let NetworkInput::Wifi { .. } = net {
            self.write_wifi_supplicant(net)?;
        }

        let content = render_network_unit(net, &self.wifi_interface)?;
        std::fs::create_dir_all(&self.network_dir).map_err(|e| FirstbootApplyError::Io {
            path: self.network_dir.display().to_string(),
            source: e,
        })?;
        let path = self.network_dir.join("10-agentx.network");
        std::fs::write(&path, content.as_bytes()).map_err(|e| FirstbootApplyError::Io {
            path: path.display().to_string(),
            source: e,
        })?;
        self.run_systemctl(&["restart", "systemd-networkd"]);
        // 确保 networkd enable（首启可能未 enable）。
        self.run_systemctl(&["enable", "systemd-networkd"]);
        Ok(path)
    }

    /// NetworkManager 路径实现：写单一 keyfile 连接，然后 reload + up。
    fn write_nm_config(
        &mut self,
        net: &NetworkInput,
    ) -> Result<PathBuf, FirstbootApplyError> {
        let content = render_nm_keyfile(net, &self.wifi_interface)?;
        std::fs::create_dir_all(&self.nm_connections_dir).map_err(|e| FirstbootApplyError::Io {
            path: self.nm_connections_dir.display().to_string(),
            source: e,
        })?;
        let path = self.nm_connections_dir.join(NM_CONNECTION_FILE);
        // keyfile 含 Wi-Fi 密码时也是 0600（NM 本身会拒绝过宽权限，这里主动遵守）。
        write_0600(&self.nm_connections_dir, &path, content.as_bytes()).map_err(|e| {
            FirstbootApplyError::Io {
                path: path.display().to_string(),
                source: e,
            }
        })?;
        self.run_command("nmcli", &["con", "reload"]);
        self.run_command("nmcli", &["con", "up", "id", "agentx-firstboot"]);
        Ok(path)
    }

    /// 写 wpa_supplicant 配置并拉起 `wpa_supplicant@<iface>` 模板单元（仅 Wi-Fi 模式调用）。
    /// 配置含明文 PSK，故 0600。返回写入的 conf 路径。
    fn write_wifi_supplicant(
        &mut self,
        net: &NetworkInput,
    ) -> Result<PathBuf, FirstbootApplyError> {
        let content = render_wpa_supplicant_conf(net)?;
        let file_name = format!("wpa_supplicant-{}.conf", self.wifi_interface);
        let path = self.wpa_dir.join(&file_name);
        // PSK 明文 → 0600（父目录 0700）。
        write_0600(&self.wpa_dir, &path, content.as_bytes()).map_err(|e| {
            FirstbootApplyError::Io {
                path: path.display().to_string(),
                source: e,
            }
        })?;
        // enable + restart wpa_supplicant@<iface>（模板单元·重配后重启认证）。
        let unit = format!("wpa_supplicant@{}", self.wifi_interface);
        self.run_systemctl(&["enable", &unit]);
        self.run_systemctl(&["restart", &unit]);
        Ok(path)
    }

    // ── 1b) 时区 ───────────────────────────────────────────────────────────────

    /// 落系统时区：① `/etc/localtime` 软链指向 `/usr/share/zoneinfo/<tz>`；
    /// ② 写 `/etc/timezone` 明文（Debian 系约定·debootstrap 镜像）；
    /// ③ best-effort `timedatectl set-timezone <tz>`（systemd 运行中时即时生效）。
    ///
    /// dry-run：写到 sys_root 下镜像路径（localtime 软链 + etc/timezone），timedatectl 只记录命令。
    /// tz 非法（不在 zoneinfo 中 / 含路径穿越）拒绝，返回 InvalidNetwork（复用错误枚举的语义槽）。
    /// 返回写入的 localtime 软链路径。
    pub fn write_timezone(
        &mut self,
        tz: &TimezoneInput,
    ) -> Result<PathBuf, FirstbootApplyError> {
        let tz_id = tz.tz.trim();
        // 基本格式校验（零网络·防路径穿越）：非空、无 ".."、无前导 "/"、仅常见 tz 字符。
        if tz_id.is_empty()
            || tz_id.contains("..")
            || tz_id.starts_with('/')
            || !tz_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+'))
        {
            return Err(FirstbootApplyError::InvalidNetwork(format!(
                "invalid timezone id: {tz_id:?}"
            )));
        }

        let zoneinfo_target = self.join_sys_root(ZONEINFO_DIR).join(tz_id);
        let localtime_link = self.join_sys_root(LOCALTIME_PATH);
        let etc_timezone = self.join_sys_root(ETC_TIMEZONE_PATH);

        // 真实模式校验 zoneinfo 条目存在（dry-run 跳过：临时根没有 zoneinfo 数据库）。
        if !self.dry_run && !zoneinfo_target.exists() {
            return Err(FirstbootApplyError::InvalidNetwork(format!(
                "timezone {tz_id} not found in {ZONEINFO_DIR}"
            )));
        }

        // 确保父目录存在（dry-run 下 /etc 镜像目录可能不存在）。
        if let Some(parent) = localtime_link.parent() {
            std::fs::create_dir_all(parent).map_err(|e| FirstbootApplyError::Io {
                path: parent.display().to_string(),
                source: e,
            })?;
        }

        // ① /etc/localtime 软链（先删旧链/文件再建·atomic-ish）。
        let _ = std::fs::remove_file(&localtime_link); // 旧链不存在则忽略
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&zoneinfo_target, &localtime_link).map_err(|e| {
                FirstbootApplyError::Io {
                    path: localtime_link.display().to_string(),
                    source: e,
                }
            })?;
        }
        #[cfg(not(unix))]
        {
            // 非 unix（本机短链检查）：写文本占位，保证流程可测。
            std::fs::write(&localtime_link, zoneinfo_target.display().to_string().as_bytes())
                .map_err(|e| FirstbootApplyError::Io {
                    path: localtime_link.display().to_string(),
                    source: e,
                })?;
        }

        // ② /etc/timezone 明文（末尾换行·Debian 约定）。
        std::fs::write(&etc_timezone, format!("{tz_id}\n").as_bytes()).map_err(|e| {
            FirstbootApplyError::Io {
                path: etc_timezone.display().to_string(),
                source: e,
            }
        })?;

        // ③ timedatectl 即时生效（systemd 运行时；dry-run 只记录）。
        self.run_timedatectl(tz_id);

        Ok(localtime_link)
    }

    // ── 2) LLM ───────────────────────────────────────────────────────────────

    /// 写 `AGENTX_HOME/llm.json`（原子 0600，复用 config::write_llm_json）。
    /// `LlmInput::Skip` 不写文件、返回 None。返回写入路径或 None。
    pub fn write_llm_config(
        &self,
        llm: &LlmInput,
    ) -> Result<Option<PathBuf>, FirstbootApplyError> {
        let endpoint = match llm_input_to_endpoint(llm) {
            Some(e) => e,
            None => return Ok(None), // Skip
        };
        write_llm_json(&self.home, &endpoint).map_err(|e| FirstbootApplyError::Io {
            path: self.home.join("llm.json").display().to_string(),
            source: e,
        })?;
        Ok(Some(self.home.join("llm.json")))
    }

    // ── 3) 持久化 firstboot 快照 ───────────────────────────────────────────────

    /// 落 `AGENTX_HOME/firstboot.json`（0600，含全量首配快照供 daemon 读）。
    /// 含 operator_credential，故同样 0600。返回写入路径。
    pub fn persist_firstboot(
        &self,
        input: &FirstbootApplyInput,
    ) -> Result<PathBuf, FirstbootApplyError> {
        let json = serde_json::to_string_pretty(input).map_err(|e| FirstbootApplyError::Io {
            path: self.home.join(FIRSTBOOT_SNAPSHOT_FILE).display().to_string(),
            source: std::io::Error::new(std::io::ErrorKind::Other, e.to_string()),
        })?;
        let path = self.home.join(FIRSTBOOT_SNAPSHOT_FILE);
        write_0600(&self.home, &path, json.as_bytes()).map_err(|e| FirstbootApplyError::Io {
            path: path.display().to_string(),
            source: e,
        })?;
        Ok(path)
    }

    // ── 4) 身份激活（真注册：issue → register）─────────────────────────────────

    /// 触发真注册：bootstrap_agent_id（向 Root issue AGIN card）→ register_with_agin_async
    /// （用 card 向 Customer EOS register）。失败明确返回 Err（不静默）。
    /// `IdentityInput::Offline` 直接 Ok(None)（成功跳过）。
    ///
    /// dry-run 不打网络，直接返回 Ok(None) 并记录意图命令。
    pub async fn trigger_identity_activation(
        &mut self,
        identity: &IdentityInput,
    ) -> Result<Option<RegistrationResult>, String> {
        let (agin_endpoint, agent_name) = match identity {
            IdentityInput::Offline => return Ok(None),
            IdentityInput::Register {
                agin_endpoint,
                agent_name,
                ..
            } => {
                let ep = agin_endpoint.trim();
                if ep.is_empty() {
                    return Err("identity activation: agin_endpoint is empty".to_string());
                }
                (ep.to_string(), agent_name.clone())
            }
        };

        if self.dry_run {
            self.recorded_commands
                .push(format!("identity:issue+register endpoint={agin_endpoint}"));
            return Ok(None);
        }

        // 步 4a：issue —— 采锚 + CSPRNG uuid → POST Root /agent-id/issue → AGIN card（落明文 sidecar）。
        let outcome = agent_id::bootstrap_agent_id(&self.home, &agin_endpoint).await;
        let card = match &outcome {
            SelfRegisterOutcome::Signed(stored) => stored.clone(),
            SelfRegisterOutcome::UnsignedLocal { reason, .. } => {
                return Err(format!(
                    "identity activation: AGIN issue failed (not signed): {reason}"
                ));
            }
        };

        // 步 4b：register —— 用 AGIN card 向 EOS register（无 install_token / 无 HMAC，card 即身份证明）。
        let agent_name = agent_name.unwrap_or_else(|| format!("agentos-x-{}", card.agin));
        let agent_version = env!("CARGO_PKG_VERSION").to_string();
        let host_fingerprint = card.canonical.clone().unwrap_or_else(|| card.agin.clone());
        let storage = self.home.join("storage");
        let flow = RegistrationFlow::new(storage);
        let kernel_card = card.to_kernel_card();
        match flow
            .register_with_agin_async(
                &agin_endpoint,
                &card.agin,
                &agent_name,
                &agent_version,
                &host_fingerprint,
                kernel_card,
            )
            .await
        {
            Ok((resp, runtime_credential)) => {
                // 2026-08-07 修复：register 下发的 HMAC credential 必须落盘（旧 `_runtime_credential`
                // 直接丢弃 → firstboot 路径装机的机器 credential 永远缺 → IM/WSS 永不可用）。
                // 与 daemon retry 路径同走 credentials/ 统一 sidecar（create_dir_all + 0600）。
                if let Some(cred) = &runtime_credential {
                    let secret_payload = serde_json::json!({
                        "credential_ref": &cred.credential_ref,
                        "api_key": &cred.api_key,
                        "api_secret": &cred.api_secret,
                        "agent_id": &cred.agent_id,
                        "organization_id": &cred.organization_id,
                        "stored_at": chrono::Utc::now().to_rfc3339(),
                    });
                    crate::registration::persist_runtime_credential_plaintext(
                        &self.home,
                        &secret_payload.to_string(),
                    );
                }
                let result = RegistrationResult {
                    status: crate::registration::RegistrationStatus::Registered,
                    agin: card.agin.clone(),
                    organization_id: resp
                        .get("organization_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    fleet_id: None,
                    environment: None,
                    platform_endpoint: Some(agin_endpoint.clone()),
                    receipt_id: None,
                    binding_id: None,
                    credential_ref: None,
                    registered_at: Some(chrono::Utc::now()),
                    rejection_reason: None,
                    failure_detail: None,
                };
                Ok(Some(result))
            }
            Err(e) => Err(format!("identity activation: AGIN register failed: {e}")),
        }
    }

    // ── 5) office gating 凭据 → /etc/agentx/eos.env ────────────────────────────

    /// 写 per-instance office gating 凭据到 `/etc/agentx/eos.env`（0600）。
    ///
    /// 仅 `organization_id` 非空时写入（企业/付费路径）；`None` → 成功跳过返回 `Ok(None)`。
    /// dry-run 下目标路径前缀替换为 `sys_root`（不碰真实 /etc），并记录意图命令。
    ///
    /// `provisioned_key_id`  = provision 成功时传入 per-instance key_id（覆盖 daemon 默认）；
    ///                          None = provision 未跑或失败（旧兜底路径 / 手动 secret 路径）。
    ///
    /// 写入内容（systemd EnvironmentFile 格式·每行 KEY=VALUE）：
    /// ```text
    /// AX_ORG_ID=<org_id>
    /// OFFICE_INSTANCE_FINGERPRINT_HASH=<sha256 of /etc/machine-id[:dmi_serial]>
    /// EOS_AUTH_KEY=<secret>     # 有值时
    /// OFFICE_EOS_THIN_HMAC_KEY_ID=<key_id>     # provisioned_key_id 有值时
    /// ```
    ///
    /// 调用方（apply_all）把失败追加进 `steps.error` 不阻断主流程（gating 是子系统）。
    pub fn write_office_gating_env(
        &mut self,
        gating: &OfficeGatingInput,
        provisioned_key_id: Option<&str>,
    ) -> Result<Option<std::path::PathBuf>, String> {
        let org_id = match &gating.organization_id {
            Some(id) if !id.trim().is_empty() => id.trim().to_string(),
            // 无 org_id：免费/个人路径，跳过写入。
            _ => return Ok(None),
        };

        // dry-run 下用 sys_root 镜像路径，不碰真实 /etc/agentx。
        let env_path = if self.dry_run {
            self.recorded_commands
                .push(format!("office_gating_env: write /etc/agentx/eos.env org_id={org_id}"));
            // dry-run 路径 = sys_root/etc/agentx/eos.env。
            self.sys_root.join("etc/agentx/eos.env")
        } else {
            std::path::PathBuf::from(crate::setup::EOS_ENV_PATH)
        };

        // 计算部署指纹（dry-run 下 /etc/machine-id 不存在→空串→哈希仍稳定）。
        let fingerprint = crate::setup::compute_deployment_fingerprint();
        let secret_ref = gating.office_gating_secret_for_env.as_deref();

        crate::setup::write_office_gating_env(
            &org_id,
            &fingerprint,
            secret_ref,
            provisioned_key_id,
            &env_path,
        )
        .map_err(|e| format!("write_office_gating_env: {e}"))?;

        Ok(Some(env_path))
    }

    // ── 6) 编排 ────────────────────────────────────────────────────────────────

    /// 编排所有步骤：locale → network → timezone → llm → persist → identity → office_gating_env。
    /// 逐步累积结果。任一步失败记录 error 继续后续步骤（让 UI 一次拿到全部失败，而非首错即停），
    /// 最终 [`ApplyReport::ok`] 反映整体。身份激活失败语义完整带出。
    ///
    /// 步骤清单（合并后真实步数 = 7）：
    ///   0) locale（区域格式 + 键盘布局·I-1/I-2）
    ///   1) network（有线 DHCP/静态/Wi-Fi·C-2）
    ///   1b) timezone（时区·C-3）
    ///   2) llm（LLM 端点配置）
    ///   3) persist（firstboot.json 快照）
    ///   4) identity（身份激活/注册）
    ///   5) office_gating_env（写 /etc/agentx/eos.env·企业/付费路径·org_id 无值时跳过）
    pub async fn apply_all(&mut self, input: &FirstbootApplyInput) -> ApplyReport {
        let mut steps = Vec::new();

        // 0) locale + keymap（区域格式 + 键盘布局·I-1/I-2）
        match self.write_locale_config(&input.locale) {
            Ok(paths) => steps.push(StepOutcome::ok(
                "locale",
                Some(
                    paths
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
            )),
            Err(e) => steps.push(StepOutcome::fail("locale", e.to_string(), None)),
        }

        // 1) network
        match self.write_network_config(&input.network) {
            Ok(path) => steps.push(StepOutcome::ok("network", Some(path.display().to_string()))),
            Err(e) => steps.push(StepOutcome::fail("network", e.to_string(), None)),
        }

        // 1b) timezone（localtime 软链 + /etc/timezone + timedatectl）
        match self.write_timezone(&input.timezone) {
            Ok(path) => steps.push(StepOutcome::ok("timezone", Some(path.display().to_string()))),
            Err(e) => steps.push(StepOutcome::fail("timezone", e.to_string(), None)),
        }

        // 2) llm
        match self.write_llm_config(&input.llm) {
            Ok(Some(path)) => {
                steps.push(StepOutcome::ok("llm", Some(path.display().to_string())))
            }
            Ok(None) => steps.push(StepOutcome::ok("llm", Some("skipped".to_string()))),
            Err(e) => steps.push(StepOutcome::fail("llm", e.to_string(), None)),
        }

        // 3) persist firstboot snapshot
        match self.persist_firstboot(input) {
            Ok(path) => steps.push(StepOutcome::ok("persist", Some(path.display().to_string()))),
            Err(e) => steps.push(StepOutcome::fail("persist", e.to_string(), None)),
        }

        // 4) identity activation（真注册）
        match self.trigger_identity_activation(&input.identity).await {
            Ok(Some(result)) => steps.push(StepOutcome::ok(
                "identity",
                Some(format!("registered agin={}", result.agin)),
            )),
            Ok(None) => steps.push(StepOutcome::ok("identity", Some("offline/skipped".to_string()))),
            Err(e) => steps.push(StepOutcome::fail("identity", e, None)),
        }

        // 5) office gating 激活
        //
        // 路径 O（offline license·优先）：offline_license Some
        //   ① load pubkeys from <sys_root>/etc/agentx/office/license_pubkeys.json
        //   ② compute_machine_anchor()
        //   ③ floor = MonotonicTimeAnchor.floor()
        //   ④ activate_from_offline_license → LicenseSnapshot
        //   ⑤ Ok → 原子写 license.dat（0600）+ observe time anchor
        //      Err → 记 error·fail-closed·不写 license.dat
        //
        // 路径 A（新 provision 路径）：org_id + activation_token 都有值（offline_license None）
        //   ① compute_deployment_fingerprint
        //   ② provision_office_credential → {key_id, secret}（dry-run 跳过·只记命令）
        //   ③ write_office_gating_env(secret=Some, key_id=Some)
        //   provision 失败 → 记 error·不崩 firstboot·不写 eos.env（fail-closed）
        //
        // 路径 B（旧兜底·向后兼容）：org_id 有值 但 activation_token 无值
        //   write_office_gating_env(secret=office_gating_secret_for_env, key_id=None)
        //
        // 路径 C：org_id 无值 → 跳过（免费/个人·成功跳过）
        {
            // ── 路径 O：offline license（优先于 EOS provision 路径）──────────────
            if let Some(ref license_str) = input.office_gating.offline_license {
                let step_name = "office_offline_license";
                if self.dry_run {
                    // dry-run：只记意图命令，不真写文件/不触 PG。
                    self.recorded_commands.push(format!(
                        "offline_license: intended write /etc/agentx/office/license.dat (dry-run)"
                    ));
                    steps.push(StepOutcome::ok(
                        step_name,
                        Some("dry-run: offline license verification skipped, intended write".to_string()),
                    ));
                } else {
                    // 路径 O 真实执行：验签 → 写 license.dat（0600 原子写）。
                    let pubkeys_path = self.sys_root.join("etc/agentx/office/license_pubkeys.json");
                    let pubkeys_result = office_suite_core::OfficePublicKeySet::load_from_json(&pubkeys_path);
                    match pubkeys_result {
                        Err(e) => {
                            tracing::error!(
                                error = %e,
                                path = %pubkeys_path.display(),
                                "firstboot: offline license pubkeys 加载失败（fail-closed）"
                            );
                            steps.push(StepOutcome::fail(
                                step_name,
                                format!("offline_license: pubkeys load failed (fail-closed): {e}"),
                                None,
                            ));
                        }
                        Ok(pubkeys) => {
                            // compute_machine_anchor
                            match office_suite_core::compute_machine_anchor() {
                                Err(e) => {
                                    tracing::error!(
                                        error = %e,
                                        "firstboot: compute_machine_anchor 失败（fail-closed）"
                                    );
                                    steps.push(StepOutcome::fail(
                                        step_name,
                                        format!("offline_license: compute_machine_anchor failed (fail-closed): {e}"),
                                        None,
                                    ));
                                }
                                Ok(anchor) => {
                                    // floor（防时钟回滚）
                                    let anchor_path = self.sys_root.join("etc/agentx/office/time.anchor");
                                    let time_anchor = office_suite_core::MonotonicTimeAnchor::new(anchor_path.clone());
                                    let floor = time_anchor.floor();
                                    let now = chrono::Utc::now();
                                    // verify + snapshot
                                    match office_suite_core::activate_from_offline_license(
                                        license_str,
                                        &pubkeys,
                                        now,
                                        floor,
                                        &anchor,
                                        office_suite_core::OFFLINE_LICENSE_GRACE_DAYS,
                                    ) {
                                        Err(e) => {
                                            tracing::error!(
                                                error = %e,
                                                "firstboot: offline license 验签失败（fail-closed·不写 license.dat）"
                                            );
                                            steps.push(StepOutcome::fail(
                                                step_name,
                                                format!("offline_license: verification failed (fail-closed): {e}"),
                                                None,
                                            ));
                                        }
                                        Ok(snapshot) => {
                                            // 原子写 license.dat（0600）
                                            let license_dat_path = self.sys_root.join("etc/agentx/office/license.dat");
                                            let parent = license_dat_path.parent().expect("license.dat parent");
                                            let write_result = (|| -> std::io::Result<()> {
                                                write_0600(parent, &license_dat_path, license_str.as_bytes())?;
                                                // observe 时间锚（防回滚）
                                                let _ = time_anchor.observe(now);
                                                Ok(())
                                            })();
                                            match write_result {
                                                Err(e) => {
                                                    tracing::error!(
                                                        error = %e,
                                                        "firstboot: 写 license.dat 失败（fail-closed）"
                                                    );
                                                    steps.push(StepOutcome::fail(
                                                        step_name,
                                                        format!("offline_license: write license.dat failed: {e}"),
                                                        None,
                                                    ));
                                                }
                                                Ok(()) => {
                                                    tracing::info!(
                                                        license_id = %snapshot.license_id,
                                                        plan_id = %snapshot.plan_id,
                                                        "firstboot: offline license 验签成功，写 license.dat"
                                                    );
                                                    steps.push(StepOutcome::ok(
                                                        step_name,
                                                        Some(format!(
                                                            "offline license activated: license_id={} plan_id={} path={}",
                                                            snapshot.license_id,
                                                            snapshot.plan_id,
                                                            license_dat_path.display(),
                                                        )),
                                                    ));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                // offline 路径已处理，跳过后续 EOS 路径
            } else {
            // ── 路径 A / B / C：EOS provision 或跳过（offline_license None 时走此分支）──

            let org_id_present = input
                .office_gating
                .organization_id
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            let token = input.office_gating.activation_token.as_deref();

            if !org_id_present {
                // 路径 C：无 org_id，跳过。
                steps.push(StepOutcome::ok(
                    "office_gating_env",
                    Some("skipped (no organization_id)".to_string()),
                ));
            } else if let Some(token_str) = token {
                // 路径 A：org + activation_token → provision → 写 eos.env。
                if self.dry_run {
                    // dry-run：不触网，只记录意图命令，再写镜像路径（secret/key_id 留空占位）。
                    let org = input.office_gating.organization_id.as_deref().unwrap_or("");
                    self.recorded_commands.push(format!(
                        "provision_office_credential: POST /eos/thin/v1/provision org={org} token=<hidden>"
                    ));
                    // dry-run 下以 gating 结构不带 secret（镜像写入不含真凭证）。
                    match self.write_office_gating_env(&input.office_gating, None) {
                        Ok(Some(path)) => steps.push(StepOutcome::ok(
                            "office_gating_env",
                            Some(format!("dry-run provision skipped, wrote {}", path.display())),
                        )),
                        Ok(None) => steps.push(StepOutcome::ok(
                            "office_gating_env",
                            Some("dry-run: skipped (no organization_id)".to_string()),
                        )),
                        Err(e) => steps.push(StepOutcome::fail("office_gating_env", e, None)),
                    }
                } else {
                    // 真实模式：调 provision 铸 per-instance 凭证。
                    // 规范名 ROOT_EOS_URL（弃用别名 OFFICE_EOS_THIN_BASE_URL）；
                    // None 时保留默认 https://eos-gating.aiagentnet.cloud（生产端点）。
                    let base_url = kernel_config::root_eos_url()
                        .unwrap_or_else(|| "https://eos-gating.aiagentnet.cloud".to_string());
                    let org = input
                        .office_gating
                        .organization_id
                        .as_deref()
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let fingerprint = crate::setup::compute_deployment_fingerprint();
                    match provision_office_credential(&base_url, token_str, &org, &fingerprint)
                        .await
                    {
                        Ok(cred) => {
                            tracing::info!(
                                key_id = %cred.key_id,
                                plan_id = %cred.plan_id,
                                "firstboot: provision ok，写 eos.env"
                            );
                            // provision 成功：把铸出的 secret + key_id 注入 gating 输入再写盘。
                            let mut gating_with_secret = input.office_gating.clone();
                            gating_with_secret.office_gating_secret_for_env =
                                Some(cred.secret.clone());
                            match self.write_office_gating_env(
                                &gating_with_secret,
                                Some(&cred.key_id),
                            ) {
                                Ok(Some(path)) => steps.push(StepOutcome::ok(
                                    "office_gating_env",
                                    Some(format!(
                                        "provisioned key_id={} path={}",
                                        cred.key_id,
                                        path.display()
                                    )),
                                )),
                                Ok(None) => steps.push(StepOutcome::ok(
                                    "office_gating_env",
                                    Some("skipped (no organization_id)".to_string()),
                                )),
                                Err(e) => {
                                    steps.push(StepOutcome::fail("office_gating_env", e, None))
                                }
                            }
                        }
                        Err(e) => {
                            // provision 失败：fail-closed，不写 eos.env，gating 不可用但 firstboot 继续。
                            tracing::warn!(error = %e, "firstboot: provision 失败，eos.env 不写入（gating fail-closed）");
                            steps.push(StepOutcome::fail(
                                "office_gating_env",
                                format!("provision failed (gating fail-closed): {e}"),
                                None,
                            ));
                        }
                    }
                }
            } else {
                // 路径 B：有 org_id 无 activation_token（旧兜底·或手动注入 secret）。
                match self.write_office_gating_env(&input.office_gating, None) {
                    Ok(Some(path)) => steps.push(StepOutcome::ok(
                        "office_gating_env",
                        Some(path.display().to_string()),
                    )),
                    Ok(None) => steps.push(StepOutcome::ok(
                        "office_gating_env",
                        Some("skipped (no organization_id)".to_string()),
                    )),
                    Err(e) => steps.push(StepOutcome::fail("office_gating_env", e, None)),
                }
            }
            } // end else (EOS provision 路径·offline_license None)
        }

        ApplyReport {
            steps,
            dry_run: self.dry_run,
            recorded_commands: self.recorded_commands.clone(),
        }
    }

    // ── systemctl / 通用命令 shell out ────────────────────────────────────────

    fn run_systemctl(&mut self, args: &[&str]) {
        self.run_command("systemctl", args);
    }

    /// best-effort shell out（systemctl / localectl / locale-gen / timedatectl 共用）。
    /// dry-run 只记录命令不执行；真实模式失败记 warn 不阻断（conf 文件已写好，重启生效）。
    fn run_command(&mut self, program: &str, args: &[&str]) {
        let rendered = if args.is_empty() {
            program.to_string()
        } else {
            format!("{program} {}", args.join(" "))
        };
        if self.dry_run {
            self.recorded_commands.push(rendered);
            return;
        }
        match std::process::Command::new(program).args(args).status() {
            Ok(status) if status.success() => {
                tracing::info!(cmd = %rendered, "firstboot_apply: command ok");
            }
            Ok(status) => {
                tracing::warn!(cmd = %rendered, code = ?status.code(), "firstboot_apply: command non-zero");
            }
            Err(e) => {
                tracing::warn!(cmd = %rendered, error = %e, "firstboot_apply: command spawn failed");
            }
        }
    }

    /// best-effort `timedatectl set-timezone <tz>`（systemd 运行时即时生效）。
    /// dry-run 只记录命令不执行；失败记 warn 不阻断（localtime 软链已落，重启生效）。
    fn run_timedatectl(&mut self, tz_id: &str) {
        self.run_command("timedatectl", &["set-timezone", tz_id]);
    }
}

// ─── 渲染 / 映射纯函数（便于测试）────────────────────────────────────────────

/// 把 [`NetworkInput`] 渲染成 systemd-networkd `.network` 文件内容。
/// 有线 `[Match] Name=en* eth*` 匹配主有线网卡（通配避免硬绑接口名）；
/// Wi-Fi `[Match] Name=<wifi_iface>` 精确匹配无线网卡（DHCP 取址·认证由 wpa_supplicant 负责）。
pub fn render_network_unit(
    net: &NetworkInput,
    wifi_iface: &str,
) -> Result<String, FirstbootApplyError> {
    let mut out = String::new();
    out.push_str("# AgentOS X firstboot 网络配置（systemd-networkd, Path B）\n");
    out.push_str("[Match]\n");
    match net {
        // Wi-Fi 精确匹配无线网卡（认证由 wpa_supplicant@<iface> 负责·此处仅取址）。
        NetworkInput::Wifi { .. } => {
            out.push_str(&format!("Name={wifi_iface}\n\n"));
        }
        // 有线（DHCP / 静态）通配主网卡。
        _ => {
            out.push_str("Name=en* eth*\n\n");
        }
    }
    out.push_str("[Network]\n");
    match net {
        NetworkInput::Dhcp => {
            out.push_str("DHCP=yes\n");
        }
        // Wi-Fi 认证后 DHCP 取址（与有线 DHCP 同·区别在 [Match] 网卡 + wpa_supplicant 认证）。
        NetworkInput::Wifi { .. } => {
            out.push_str("DHCP=yes\n");
        }
        NetworkInput::Static {
            ip,
            prefix_len,
            gateway,
            dns,
        } => {
            let ip = ip.trim();
            let gateway = gateway.trim();
            if ip.is_empty() {
                return Err(FirstbootApplyError::InvalidNetwork(
                    "static ip is empty".to_string(),
                ));
            }
            if *prefix_len > 128 {
                return Err(FirstbootApplyError::InvalidNetwork(format!(
                    "prefix_len {prefix_len} out of range (0-128)"
                )));
            }
            out.push_str("DHCP=no\n");
            out.push_str(&format!("Address={ip}/{prefix_len}\n"));
            if !gateway.is_empty() {
                out.push_str(&format!("Gateway={gateway}\n"));
            }
            for d in dns.iter().map(|d| d.trim()).filter(|d| !d.is_empty()) {
                out.push_str(&format!("DNS={d}\n"));
            }
        }
    }
    Ok(out)
}

/// 固定 NM connection uuid（v4），保证多次 firstboot 写同一条连接（覆盖而非新增乱序）。
/// keyfile 用 `id=agentx-firstboot` + 此 uuid，reload 后 `nmcli con up id agentx-firstboot` 稳定命中。
fn nm_connection_uuid() -> uuid::Uuid {
    // 硬编码 v4 uuid：keyfile 身份标识，非安全随机源。用 crate 已有 uuid 解析常量。
    uuid::Uuid::parse_str("a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d").expect("valid constant uuid")
}

/// 把 [`NetworkInput`] 渲染成 NetworkManager keyfile（`.nmconnection`）内容。
///
/// 桌面版 ISO 用 NetworkManager 接管网络（与 COSMIC 网络托盘一致）。keyfile 格式遵循
/// NetworkManager `ifcfg-rh` 之外的 `keyfile` plugin 标准：
///   - `[connection]`：id / uuid / type / autoconnect / timestamp
///   - `[ipv4]`：method=auto|manual + address/dns（静态）
///   - `[ipv6]`：method=ignore（首版只支持 IPv4，IPv6 后续扩展）
///   - `[wifi]`（Wi-Fi）：ssid / mode=infrastructure
///   - `[wifi-security]`（Wi-Fi 加密）：key-mgmt=wpa-psk / psk=...
///
/// SSID 在 keyfile 中以字节数组形式写入（`ssid=...;` 十六进制分号格式）避免编码歧义。
pub fn render_nm_keyfile(
    net: &NetworkInput,
    wifi_iface: &str,
) -> Result<String, FirstbootApplyError> {
    let mut out = String::new();
    out.push_str("# AgentOS X firstboot 网络配置（NetworkManager keyfile, C-2）\n");
    out.push_str("[connection]\n");
    out.push_str("id=agentx-firstboot\n");
    out.push_str(&format!("uuid={}\n", nm_connection_uuid()));
    out.push_str("autoconnect=true\n");
    out.push_str("autoconnect-priority=100\n");

    match net {
        NetworkInput::Dhcp | NetworkInput::Static { .. } => {
            out.push_str("type=ethernet\n");
            out.push_str("\n[ethernet]\n");
            // 有线：不绑具体接口，让 NM 自动选可用有线网卡。
            out.push_str("\n[ipv4]\n");
            match net {
                NetworkInput::Dhcp => {
                    out.push_str("method=auto\n");
                }
                NetworkInput::Static {
                    ip,
                    prefix_len,
                    gateway,
                    dns,
                } => {
                    let ip = ip.trim();
                    let gateway = gateway.trim();
                    if ip.is_empty() {
                        return Err(FirstbootApplyError::InvalidNetwork(
                            "static ip is empty".to_string(),
                        ));
                    }
                    if *prefix_len > 32 {
                        return Err(FirstbootApplyError::InvalidNetwork(format!(
                            "prefix_len {prefix_len} out of range (0-32) for ipv4"
                        )));
                    }
                    out.push_str("method=manual\n");
                    out.push_str(&format!("address1={ip}/{prefix_len}"));
                    if !gateway.is_empty() {
                        out.push_str(&format!(",{gateway}"));
                    }
                    out.push('\n');
                    for d in dns.iter().map(|d| d.trim()).filter(|d| !d.is_empty()) {
                        out.push_str(&format!("dns={d};\n"));
                    }
                }
                NetworkInput::Wifi { .. } => unreachable!("handled below"),
            }
        }
        NetworkInput::Wifi { ssid, password } => {
            let ssid = ssid.trim();
            if ssid.is_empty() {
                return Err(FirstbootApplyError::InvalidNetwork(
                    "wifi ssid is empty".to_string(),
                ));
            }
            if ssid.chars().any(|c| c.is_control()) || password.chars().any(|c| c.is_control()) {
                return Err(FirstbootApplyError::InvalidNetwork(
                    "wifi ssid/password contains control characters".to_string(),
                ));
            }
            out.push_str("type=wifi\n");
            out.push_str("\n[wifi]\n");
            out.push_str("mode=infrastructure\n");
            // ssid 以分号分隔的十六进制字节数组写入（NetworkManager keyfile 标准）。
            let ssid_hex: String = ssid
                .as_bytes()
                .iter()
                .map(|b| format!("{:02x}", b))
                .collect::<Vec<_>>()
                .join(";");
            out.push_str(&format!("ssid={ssid_hex};\n"));
            // 绑定无线接口（避免多无线网卡时 NM 挑错）。
            out.push_str(&format!("interface-name={wifi_iface}\n"));

            if !password.is_empty() {
                out.push_str("\n[wifi-security]\n");
                out.push_str("key-mgmt=wpa-psk\n");
                // psk 明文（keyfile 0600 保护）；NM 也可接受，首次连接后可能重写。
                out.push_str(&format!("psk={}\n", escape_nm_value(password)));
            } else {
                // 开放网络。
                out.push_str("\n[wifi-security]\n");
                out.push_str("key-mgmt=none\n");
            }
            out.push_str("\n[ipv4]\n");
            out.push_str("method=auto\n");
        }
    }

    // IPv6 首版忽略（避免链路本地/隐私地址干扰桌面体验）。
    out.push_str("\n[ipv6]\n");
    out.push_str("method=ignore\n");
    Ok(out)
}

/// 转义 NetworkManager keyfile 字符串值里的特殊字符（目前只处理换行/回车，NM 值里不应出现）。
fn escape_nm_value(s: &str) -> String {
    s.replace('\n', "\\n").replace('\r', "\\r")
}

/// 把 Wi-Fi [`NetworkInput::Wifi`] 渲染成 wpa_supplicant 配置内容。
///
/// 加密网络（密码非空）用 `psk="..."`（明文 PSK·文件 0600 保护）；
/// 开放网络（密码为空）用 `key_mgmt=NONE`。SSID/密码内出现 `"` 或 `\` 时做转义，
/// 防止配置注入。非 Wi-Fi 入参返回 InvalidNetwork。
pub fn render_wpa_supplicant_conf(net: &NetworkInput) -> Result<String, FirstbootApplyError> {
    let (ssid, password) = match net {
        NetworkInput::Wifi { ssid, password } => (ssid.trim(), password.as_str()),
        _ => {
            return Err(FirstbootApplyError::InvalidNetwork(
                "render_wpa_supplicant_conf called with non-Wifi input".to_string(),
            ));
        }
    };
    if ssid.is_empty() {
        return Err(FirstbootApplyError::InvalidNetwork(
            "wifi ssid is empty".to_string(),
        ));
    }
    // 控制字符（含换行/回车）会破坏 conf 行结构 → 配置注入 → 直接拒绝。
    if ssid.chars().any(|c| c.is_control()) || password.chars().any(|c| c.is_control()) {
        return Err(FirstbootApplyError::InvalidNetwork(
            "wifi ssid/password contains control characters".to_string(),
        ));
    }

    let mut out = String::new();
    out.push_str("# AgentOS X firstboot Wi-Fi 配置（wpa_supplicant）\n");
    out.push_str("ctrl_interface=/run/wpa_supplicant\n");
    out.push_str("update_config=1\n\n");
    out.push_str("network={\n");
    out.push_str(&format!("\tssid=\"{}\"\n", escape_wpa(ssid)));
    if password.is_empty() {
        // 开放网络（无加密）。
        out.push_str("\tkey_mgmt=NONE\n");
    } else {
        // WPA-PSK：明文 psk（wpa_supplicant 接受带引号的 8–63 字符明文口令）。
        out.push_str(&format!("\tpsk=\"{}\"\n", escape_wpa(password)));
    }
    out.push_str("}\n");
    Ok(out)
}

/// 转义 wpa_supplicant 字符串字面量里的 `\` 和 `"`（防配置注入·先转反斜杠再转引号）。
fn escape_wpa(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// 渲染 `/etc/locale.conf` 内容（区域格式·LANG + 全部 LC_*）。
///
/// 财税办公套件需要正确本地格式（日期 / 货币 / 数字），故把 LANG 同时铺到全部 LC_* 分类，
/// 保证记账金额、发票日期等按区域规范显示。
pub fn render_locale_conf(locale: &str) -> String {
    let locale = locale.trim();
    let mut out = String::new();
    out.push_str("# AgentOS X firstboot 区域格式配置（localectl set-locale 语义）\n");
    out.push_str(&format!("LANG={locale}\n"));
    // 铺满 LC_* 分类（日期/货币/数字/排序/度量等）——财税办公套件依赖本地格式。
    for cat in [
        "LC_CTYPE",
        "LC_NUMERIC",
        "LC_TIME",
        "LC_COLLATE",
        "LC_MONETARY",
        "LC_MESSAGES",
        "LC_PAPER",
        "LC_NAME",
        "LC_ADDRESS",
        "LC_TELEPHONE",
        "LC_MEASUREMENT",
        "LC_IDENTIFICATION",
    ] {
        out.push_str(&format!("{cat}={locale}\n"));
    }
    out
}

/// 渲染 `/etc/vconsole.conf` 内容（虚拟控制台键盘布局 KEYMAP=）。
pub fn render_vconsole_conf(keymap: &str) -> String {
    let keymap = keymap.trim();
    let mut out = String::new();
    out.push_str("# AgentOS X firstboot 控制台键盘布局（localectl set-keymap 语义）\n");
    out.push_str(&format!("KEYMAP={keymap}\n"));
    out
}

/// 渲染 `/etc/X11/xorg.conf.d/00-keyboard.conf` 内容（图形会话键盘布局 XkbLayout）。
pub fn render_x11_keyboard_conf(keymap: &str) -> String {
    let keymap = keymap.trim();
    let mut out = String::new();
    out.push_str("# AgentOS X firstboot 图形会话键盘布局（localectl set-x11-keymap 语义）\n");
    out.push_str("Section \"InputClass\"\n");
    out.push_str("        Identifier \"system-keyboard\"\n");
    out.push_str("        MatchIsKeyboard \"on\"\n");
    out.push_str(&format!("        Option \"XkbLayout\" \"{keymap}\"\n"));
    out.push_str("EndSection\n");
    out
}

/// 把 [`LlmInput`] 映射成 [`LlmEndpoint`]（写 llm.json 用）。`Skip` 返回 None。
pub fn llm_input_to_endpoint(llm: &LlmInput) -> Option<LlmEndpoint> {
    match llm {
        LlmInput::Skip => None,
        LlmInput::Remote {
            base_url,
            api_key,
            model,
        } => Some(LlmEndpoint {
            protocol: LlmProtocol::default(), // openai_chat（远端 OpenAI 兼容默认）
            base_url: base_url.clone(),
            api_key: api_key.clone(),
            model: model.clone(),
            max_tokens: Some(4096),
            temperature: None,
            extra_headers: None,
            auth: Default::default(),
            oauth: None,
        }),
        LlmInput::Local {
            model_path,
            base_url,
        } => Some(LlmEndpoint {
            protocol: LlmProtocol::default(),
            base_url: base_url
                .clone()
                .unwrap_or_else(|| "http://127.0.0.1:8080".to_string()),
            api_key: "local".to_string(),
            model: Path::new(model_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(model_path)
                .to_string(),
            max_tokens: Some(4096),
            temperature: None,
            extra_headers: None,
            auth: Default::default(),
            oauth: None,
        }),
    }
}

/// 原子 0600 写文件（父目录 0700）；与 config::write_llm_json 同范式，供 firstboot.json 复用。
fn write_0600(dir: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(bytes)?;
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)?;
        std::fs::write(path, bytes)?;
    }
    Ok(())
}

// ─── 测试 ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // ── 网络单元渲染 ─────────────────────────────────────────────────────────────

    #[test]
    fn render_static_network_unit_contains_address_gateway_dns() {
        let net = NetworkInput::Static {
            ip: "192.0.2.10".into(),
            prefix_len: 24,
            gateway: "192.168.1.1".into(),
            dns: vec!["8.8.8.8".into(), "1.1.1.1".into()],
        };
        let unit = render_network_unit(&net, "wlan0").unwrap();
        assert!(unit.contains("[Match]"));
        assert!(unit.contains("[Network]"));
        assert!(unit.contains("DHCP=no"));
        assert!(unit.contains("Address=192.0.2.10/24"));
        assert!(unit.contains("Gateway=192.168.1.1"));
        assert!(unit.contains("DNS=8.8.8.8"));
        assert!(unit.contains("DNS=1.1.1.1"));
    }

    #[test]
    fn render_dhcp_network_unit() {
        let unit = render_network_unit(&NetworkInput::Dhcp, "wlan0").unwrap();
        assert!(unit.contains("DHCP=yes"));
        assert!(!unit.contains("Address="));
    }

    #[test]
    fn render_static_empty_ip_errors() {
        let net = NetworkInput::Static {
            ip: "  ".into(),
            prefix_len: 24,
            gateway: "192.168.1.1".into(),
            dns: vec![],
        };
        assert!(matches!(
            render_network_unit(&net, "wlan0"),
            Err(FirstbootApplyError::InvalidNetwork(_))
        ));
    }

    #[test]
    fn render_static_prefix_out_of_range_errors() {
        let net = NetworkInput::Static {
            ip: "10.0.0.2".into(),
            prefix_len: 200,
            gateway: "10.0.0.1".into(),
            dns: vec![],
        };
        assert!(matches!(
            render_network_unit(&net, "wlan0"),
            Err(FirstbootApplyError::InvalidNetwork(_))
        ));
    }

    #[test]
    fn render_wifi_network_unit_matches_iface_and_dhcp() {
        let net = NetworkInput::Wifi {
            ssid: "Cafe".into(),
            password: "hunter2pass".into(),
        };
        let unit = render_network_unit(&net, "wlan0").unwrap();
        // Wi-Fi 走 DHCP 取址，[Match] 精确匹配无线网卡名（不走 en*/eth* 通配）。
        assert!(unit.contains("Name=wlan0"));
        assert!(!unit.contains("en* eth*"));
        assert!(unit.contains("DHCP=yes"));
    }

    // ── wpa_supplicant 渲染 ───────────────────────────────────────────────────────

    #[test]
    fn render_wpa_supplicant_secured() {
        let net = NetworkInput::Wifi {
            ssid: "Home".into(),
            password: "s3cretpass".into(),
        };
        let conf = render_wpa_supplicant_conf(&net).unwrap();
        assert!(conf.contains("ssid=\"Home\""));
        assert!(conf.contains("psk=\"s3cretpass\""));
        assert!(!conf.contains("key_mgmt=NONE"));
    }

    #[test]
    fn render_wpa_supplicant_open_network() {
        let net = NetworkInput::Wifi {
            ssid: "FreeWifi".into(),
            password: "".into(),
        };
        let conf = render_wpa_supplicant_conf(&net).unwrap();
        assert!(conf.contains("ssid=\"FreeWifi\""));
        assert!(conf.contains("key_mgmt=NONE"));
        assert!(!conf.contains("psk="));
    }

    #[test]
    fn render_wpa_supplicant_escapes_quotes_and_backslash() {
        let net = NetworkInput::Wifi {
            ssid: "My\"Net".into(),
            password: "pa\\ss\"word".into(),
        };
        let conf = render_wpa_supplicant_conf(&net).unwrap();
        assert!(conf.contains("ssid=\"My\\\"Net\""));
        assert!(conf.contains("psk=\"pa\\\\ss\\\"word\""));
        assert_eq!(conf.lines().filter(|l| l.trim() == "network={").count(), 1);
    }

    #[test]
    fn render_wpa_supplicant_rejects_control_chars() {
        let net = NetworkInput::Wifi {
            ssid: "evil\nnetwork={".into(),
            password: "x".into(),
        };
        assert!(matches!(
            render_wpa_supplicant_conf(&net),
            Err(FirstbootApplyError::InvalidNetwork(_))
        ));
    }

    #[test]
    fn render_wpa_supplicant_empty_ssid_errors() {
        let net = NetworkInput::Wifi {
            ssid: "  ".into(),
            password: "x".into(),
        };
        assert!(matches!(
            render_wpa_supplicant_conf(&net),
            Err(FirstbootApplyError::InvalidNetwork(_))
        ));
    }

    #[test]
    fn dry_run_write_wifi_writes_supplicant_and_records_units() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run_with_backend(
            tmp.path(),
            NetworkBackend::SystemdNetworkd,
        );
        let net = NetworkInput::Wifi {
            ssid: "OfficeNet".into(),
            password: "officepass".into(),
        };
        let path = applier.write_network_config(&net).unwrap();
        assert!(path.starts_with(tmp.path()));
        let net_unit = std::fs::read_to_string(&path).unwrap();
        assert!(net_unit.contains("Name=wlan0"));
        let wpa_path = applier.wpa_dir().join("wpa_supplicant-wlan0.conf");
        let wpa = std::fs::read_to_string(&wpa_path).unwrap();
        assert!(wpa.contains("ssid=\"OfficeNet\""));
        assert!(wpa.contains("psk=\"officepass\""));
        let cmds = applier.recorded_commands();
        assert!(cmds.iter().any(|c| c.contains("wpa_supplicant@wlan0")));
        assert!(cmds.iter().any(|c| c.contains("restart systemd-networkd")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&wpa_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "wpa_supplicant.conf 含明文 PSK 必须 0600");
        }
    }

    // ── NetworkManager keyfile 渲染 ───────────────────────────────────────────────

    #[test]
    fn render_nm_keyfile_dhcp_ethernet() {
        let net = NetworkInput::Dhcp;
        let conf = render_nm_keyfile(&net, "wlan0").unwrap();
        assert!(conf.contains("id=agentx-firstboot"));
        assert!(conf.contains("type=ethernet"));
        assert!(conf.contains("method=auto"));
        assert!(conf.contains("[ipv6]\nmethod=ignore"));
    }

    #[test]
    fn render_nm_keyfile_static_ipv4() {
        let net = NetworkInput::Static {
            ip: "10.0.0.5".into(),
            prefix_len: 24,
            gateway: "10.0.0.1".into(),
            dns: vec!["8.8.8.8".into(), "8.8.4.4".into()],
        };
        let conf = render_nm_keyfile(&net, "wlan0").unwrap();
        assert!(conf.contains("method=manual"));
        assert!(conf.contains("address1=10.0.0.5/24,10.0.0.1"));
        assert!(conf.contains("dns=8.8.8.8;"));
        assert!(conf.contains("dns=8.8.4.4;"));
    }

    #[test]
    fn render_nm_keyfile_wifi_secured() {
        let net = NetworkInput::Wifi {
            ssid: "Home".into(),
            password: "s3cretpass".into(),
        };
        let conf = render_nm_keyfile(&net, "wlan0").unwrap();
        assert!(conf.contains("type=wifi"));
        assert!(conf.contains("mode=infrastructure"));
        // "Home" 十六进制：48 6f 6d 65
        assert!(conf.contains("ssid=48;6f;6d;65;"));
        assert!(conf.contains("interface-name=wlan0"));
        assert!(conf.contains("key-mgmt=wpa-psk"));
        assert!(conf.contains("psk=s3cretpass"));
        assert!(!conf.contains("key-mgmt=none"));
    }

    #[test]
    fn render_nm_keyfile_wifi_open_network() {
        let net = NetworkInput::Wifi {
            ssid: "FreeWifi".into(),
            password: "".into(),
        };
        let conf = render_nm_keyfile(&net, "wlan0").unwrap();
        assert!(conf.contains("type=wifi"));
        assert!(conf.contains("key-mgmt=none"));
        assert!(!conf.contains("psk="));
    }

    #[test]
    fn render_nm_keyfile_rejects_empty_ssid_and_control_chars() {
        let empty = NetworkInput::Wifi {
            ssid: "   ".into(),
            password: "x".into(),
        };
        assert!(matches!(
            render_nm_keyfile(&empty, "wlan0"),
            Err(FirstbootApplyError::InvalidNetwork(_))
        ));
        let evil = NetworkInput::Wifi {
            ssid: "evil\nnetwork".into(),
            password: "x".into(),
        };
        assert!(matches!(
            render_nm_keyfile(&evil, "wlan0"),
            Err(FirstbootApplyError::InvalidNetwork(_))
        ));
    }

    #[test]
    fn dry_run_write_wifi_nm_writes_keyfile_and_records_nmcli() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run_with_backend(
            tmp.path(),
            NetworkBackend::NetworkManager,
        );
        let net = NetworkInput::Wifi {
            ssid: "OfficeNet".into(),
            password: "officepass".into(),
        };
        let path = applier.write_network_config(&net).unwrap();
        assert!(path.ends_with("agentx-firstboot.nmconnection"));
        let conf = std::fs::read_to_string(&path).unwrap();
        assert!(conf.contains("id=agentx-firstboot"));
        assert!(conf.contains("type=wifi"));
        assert!(conf.contains("psk=officepass"));
        let cmds = applier.recorded_commands();
        assert!(cmds.iter().any(|c| c.contains("nmcli con reload")));
        assert!(cmds.iter().any(|c| c.contains("nmcli con up id agentx-firstboot")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "NM keyfile 含明文 PSK 必须 0600");
        }
    }

    // ── 时区 ─────────────────────────────────────────────────────────────────────

    #[test]
    fn old_snapshot_without_timezone_defaults_shanghai() {
        // 旧快照（无 timezone 字段）应被 serde default 兜底为 Asia/Shanghai，不报错。
        let json = r#"{"network":{"mode":"dhcp"},"llm":{"mode":"skip"},"identity":{"mode":"offline"}}"#;
        let parsed: FirstbootApplyInput = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.timezone.tz, "Asia/Shanghai");
    }

    #[test]
    fn write_timezone_dry_run_links_localtime_and_records_timedatectl() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let path = applier
            .write_timezone(&TimezoneInput { tz: "Asia/Shanghai".into() })
            .unwrap();
        // localtime 链落在 sys_root 镜像下。
        assert!(path.starts_with(tmp.path()));
        assert!(path.ends_with("etc/localtime"));
        // /etc/timezone 明文写入。
        let etc_tz = tmp.path().join("etc/timezone");
        let content = std::fs::read_to_string(&etc_tz).unwrap();
        assert_eq!(content.trim(), "Asia/Shanghai");
        // timedatectl 命令被记录（dry-run 不执行）。
        assert!(applier
            .recorded_commands()
            .iter()
            .any(|c| c.contains("timedatectl set-timezone Asia/Shanghai")));
    }

    #[test]
    fn write_timezone_rejects_path_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let r = applier.write_timezone(&TimezoneInput { tz: "../../etc/shadow".into() });
        assert!(matches!(r, Err(FirstbootApplyError::InvalidNetwork(_))));
    }

    // ── I-1 / I-2 键盘布局 + 区域格式 ──────────────────────────────────────────

    #[test]
    fn locale_from_language_links_keymap_and_locale() {
        let zh = LocaleInput::from_language("zh-CN");
        assert_eq!(zh.locale, "zh_CN.UTF-8");
        assert_eq!(zh.keymap, "cn");
        let en = LocaleInput::from_language("en");
        assert_eq!(en.locale, "en_US.UTF-8");
        assert_eq!(en.keymap, "us");
        // 未知语言兜底简体中文（不 panic）。
        let unknown = LocaleInput::from_language("xx-YY");
        assert_eq!(unknown.locale, "zh_CN.UTF-8");
        assert_eq!(unknown.keymap, "cn");
    }

    #[test]
    fn render_locale_conf_spreads_lang_to_all_lc_categories() {
        let conf = render_locale_conf("zh_CN.UTF-8");
        assert!(conf.contains("LANG=zh_CN.UTF-8"));
        assert!(conf.contains("LC_TIME=zh_CN.UTF-8"), "日期格式");
        assert!(conf.contains("LC_MONETARY=zh_CN.UTF-8"), "货币格式");
        assert!(conf.contains("LC_NUMERIC=zh_CN.UTF-8"), "数字格式");
    }

    #[test]
    fn render_vconsole_and_x11_keymap() {
        assert!(render_vconsole_conf("cn").contains("KEYMAP=cn"));
        let x11 = render_x11_keyboard_conf("us");
        assert!(x11.contains("XkbLayout"));
        assert!(x11.contains("\"us\""));
        assert!(x11.contains("MatchIsKeyboard"));
    }

    #[test]
    fn write_locale_config_writes_three_confs_and_records_localectl() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let loc = LocaleInput::from_language("zh-CN");
        let paths = applier.write_locale_config(&loc).unwrap();
        assert_eq!(paths.len(), 3);

        let locale_conf =
            std::fs::read_to_string(applier.etc_dir().join("locale.conf")).unwrap();
        assert!(locale_conf.contains("LANG=zh_CN.UTF-8"));
        let vconsole =
            std::fs::read_to_string(applier.etc_dir().join("vconsole.conf")).unwrap();
        assert!(vconsole.contains("KEYMAP=cn"));
        let x11 = std::fs::read_to_string(
            applier
                .etc_dir()
                .join("X11/xorg.conf.d")
                .join(X11_KEYBOARD_CONF_FILE),
        )
        .unwrap();
        assert!(x11.contains("\"cn\""));

        // locale.gen 列入目标 locale（locale-gen 才能生成数据）。
        let gen = std::fs::read_to_string(applier.etc_dir().join("locale.gen")).unwrap();
        assert!(gen.lines().any(|l| {
            let t = l.trim();
            !t.starts_with('#') && t.starts_with("zh_CN.UTF-8")
        }));

        // localectl + locale-gen 命令被记录（dry-run 不执行）。
        let cmds = applier.recorded_commands();
        assert!(cmds.iter().any(|c| c.contains("set-locale LANG=zh_CN.UTF-8")));
        assert!(cmds.iter().any(|c| c.contains("set-keymap cn")));
        assert!(cmds.iter().any(|c| c.contains("set-x11-keymap cn")));
        assert!(cmds.iter().any(|c| c == "locale-gen"));
    }

    #[test]
    fn write_locale_config_empty_locale_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let loc = LocaleInput {
            locale: "  ".into(),
            keymap: "cn".into(),
        };
        assert!(matches!(
            applier.write_locale_config(&loc),
            Err(FirstbootApplyError::InvalidLocale(_))
        ));
    }

    #[test]
    fn ensure_locale_gen_uncomments_existing_line() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        std::fs::create_dir_all(applier.etc_dir()).unwrap();
        // 预置一个注释掉的 zh_CN 行 + 一个别的 locale。
        std::fs::write(
            applier.etc_dir().join("locale.gen"),
            "# en_US.UTF-8 UTF-8\n# zh_CN.UTF-8 UTF-8\n",
        )
        .unwrap();
        let loc = LocaleInput::from_language("zh-CN");
        applier.write_locale_config(&loc).unwrap();
        let gen = std::fs::read_to_string(applier.etc_dir().join("locale.gen")).unwrap();
        // zh_CN 行已解注释，en_US 行仍注释。
        assert!(gen.contains("\nzh_CN.UTF-8 UTF-8") || gen.starts_with("zh_CN.UTF-8 UTF-8"));
        assert!(gen.contains("# en_US.UTF-8 UTF-8"));
    }

    // ── LLM 映射 ─────────────────────────────────────────────────────────────────

    #[test]
    fn llm_remote_maps_to_endpoint() {
        let llm = LlmInput::Remote {
            base_url: "https://api.deepseek.com".into(),
            api_key: "sk-x".into(),
            model: "deepseek-v4-pro".into(),
        };
        let ep = llm_input_to_endpoint(&llm).unwrap();
        assert_eq!(ep.base_url, "https://api.deepseek.com");
        assert_eq!(ep.api_key, "sk-x");
        assert_eq!(ep.model, "deepseek-v4-pro");
        assert_eq!(ep.protocol.label(), "openai_chat");
    }

    #[test]
    fn llm_skip_maps_to_none() {
        assert!(llm_input_to_endpoint(&LlmInput::Skip).is_none());
    }

    #[test]
    fn llm_local_uses_loopback_default_and_filename_model() {
        let llm = LlmInput::Local {
            model_path: "/opt/agentx/models/qwen3-4b.gguf".into(),
            base_url: None,
        };
        let ep = llm_input_to_endpoint(&llm).unwrap();
        assert_eq!(ep.base_url, "http://127.0.0.1:8080");
        assert_eq!(ep.model, "qwen3-4b.gguf");
    }

    // ── dry-run 集成 ─────────────────────────────────────────────────────────────

    #[test]
    fn dry_run_write_network_records_systemctl_and_writes_temp() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        assert!(applier.is_dry_run());
        let net = NetworkInput::Static {
            ip: "192.0.2.10".into(),
            prefix_len: 24,
            gateway: "192.168.1.1".into(),
            dns: vec!["8.8.8.8".into()],
        };
        let path = applier.write_network_config(&net).unwrap();
        assert!(path.starts_with(tmp.path()));
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("Address=192.0.2.10/24"));
        assert!(applier
            .recorded_commands()
            .iter()
            .any(|c| c.contains("restart systemd-networkd")));
    }

    #[test]
    fn dry_run_write_llm_json_content_0600_path() {
        let tmp = tempfile::tempdir().unwrap();
        let applier = FirstbootApplier::new_dry_run(tmp.path());
        let llm = LlmInput::Remote {
            base_url: "https://api.deepseek.com".into(),
            api_key: "sk-secret".into(),
            model: "deepseek-v4-pro".into(),
        };
        let path = applier.write_llm_config(&llm).unwrap().unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let loaded =
            crate::config::llm_endpoint_load_from_sidecar(applier.home()).expect("should load");
        assert_eq!(loaded.api_key, "sk-secret");
        assert_eq!(loaded.model, "deepseek-v4-pro");
        assert!(written.contains("deepseek-v4-pro"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "llm.json must be 0600");
        }
    }

    #[test]
    fn persist_firstboot_roundtrips() {
        let tmp = tempfile::tempdir().unwrap();
        let applier = FirstbootApplier::new_dry_run(tmp.path());
        let input = FirstbootApplyInput {
            network: NetworkInput::Dhcp,
            timezone: TimezoneInput { tz: "UTC".into() },
            llm: LlmInput::Skip,
            identity: IdentityInput::Offline,
            ..Default::default()
        };
        let path = applier.persist_firstboot(&input).unwrap();
        let data = std::fs::read_to_string(&path).unwrap();
        let parsed: FirstbootApplyInput = serde_json::from_str(&data).unwrap();
        assert_eq!(parsed.network, NetworkInput::Dhcp);
        assert_eq!(parsed.timezone, TimezoneInput { tz: "UTC".into() });
        assert_eq!(parsed.llm, LlmInput::Skip);
        assert_eq!(parsed.identity, IdentityInput::Offline);
    }

    #[tokio::test]
    async fn apply_all_dry_run_offline_skip_all_ok() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let input = FirstbootApplyInput {
            network: NetworkInput::Dhcp,
            timezone: TimezoneInput::default(),
            llm: LlmInput::Skip,
            identity: IdentityInput::Offline,
            ..Default::default()
        };
        let report = applier.apply_all(&input).await;
        assert!(report.ok(), "all steps should succeed: {:?}", report.steps);
        // locale + network + timezone + llm + persist + identity + office_gating_env = 7 步。
        assert_eq!(report.steps.len(), 7);
        assert!(report.dry_run);
        // locale 步成功（默认简体中文联动）。
        let locale = report.steps.iter().find(|s| s.step == "locale").unwrap();
        assert!(locale.success);
        // timezone 步成功。
        assert!(report.steps.iter().any(|s| s.step == "timezone" && s.success));
        // identity dry-run + offline → skipped, no network call.
        let identity = report.steps.iter().find(|s| s.step == "identity").unwrap();
        assert!(identity.success);
        // office_gating_env：无 org_id → 跳过（也是成功）。
        let gating = report.steps.iter().find(|s| s.step == "office_gating_env").unwrap();
        assert!(gating.success);
        assert!(gating.detail.as_deref().unwrap_or("").contains("skipped"));
    }

    // ── office gating env 专项测试 ─────────────────────────────────────────────

    #[test]
    fn write_office_gating_env_dry_run_writes_to_sys_root() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let gating = OfficeGatingInput {
            organization_id: Some("org-dry-run-test".into()),
            activation_token: None,
            // 🔴 测试用占位符，绝非真密钥
            office_gating_secret_for_env: Some("placeholder-test-only".into()),
            offline_license: None,
        };
        // provisioned_key_id = None（旧兜底路径·无 provision）
        let result = applier.write_office_gating_env(&gating, None).unwrap();
        // dry-run 下应返回 sys_root 下的镜像路径，而不是真实 /etc/agentx/eos.env。
        let path = result.expect("应返回写入路径");
        assert!(path.starts_with(tmp.path()), "dry-run 路径应在临时目录下");
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("AX_ORG_ID=org-dry-run-test"));
        assert!(content.contains("OFFICE_INSTANCE_FINGERPRINT_HASH="));
        assert!(content.contains("EOS_AUTH_KEY=placeholder-test-only"));
        // key_id 未传 → 不应有 KEY_ID 行。
        assert!(
            !content.contains("OFFICE_EOS_THIN_HMAC_KEY_ID="),
            "无 provisioned_key_id 时不应写 KEY_ID 行"
        );
    }

    #[test]
    fn write_office_gating_env_with_key_id_writes_key_id_line() {
        // 验证 provisioned_key_id 有值时 eos.env 包含 OFFICE_EOS_THIN_HMAC_KEY_ID 行。
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let gating = OfficeGatingInput {
            organization_id: Some("org-provision-test".into()),
            activation_token: None,
            // 🔴 测试占位符，绝非真密钥
            office_gating_secret_for_env: Some("test-secret-placeholder".into()),
            offline_license: None,
        };
        let key_id = "office-org0d325-testfppr-bd388144"; // 模拟 provision 返回值（结构样式）
        let result = applier.write_office_gating_env(&gating, Some(key_id)).unwrap();
        let path = result.expect("应返回写入路径");
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("AX_ORG_ID=org-provision-test"));
        assert!(content.contains("EOS_AUTH_KEY=test-secret-placeholder"));
        assert!(
            content.contains(&format!("OFFICE_EOS_THIN_HMAC_KEY_ID={key_id}")),
            "provisioned_key_id 应写入 KEY_ID 行，content={content}"
        );
    }

    #[test]
    fn provisioned_credential_json_decode() {
        // 验证 ProvisionedCredential serde 解码（provision 响应格式·结构正确就行）。
        let json = r#"{
            "key_id": "office-org0d325-testfppr-bd388144",
            "secret": "aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899",
            "plan_id": "enterprise_custom"
        }"#;
        let cred: ProvisionedCredential = serde_json::from_str(json).unwrap();
        assert_eq!(cred.key_id, "office-org0d325-testfppr-bd388144");
        assert_eq!(cred.plan_id, "enterprise_custom");
        // secret 字段存在且非空（长度 = 64 hex chars）。
        assert_eq!(cred.secret.len(), 64);
    }

    #[test]
    fn write_office_gating_env_no_org_id_skips() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let gating = OfficeGatingInput {
            organization_id: None, // 无 org_id → 跳过
            activation_token: None,
            office_gating_secret_for_env: None,
            offline_license: None,
        };
        let result = applier.write_office_gating_env(&gating, None).unwrap();
        assert!(result.is_none(), "无 org_id 应返回 None（跳过）");
    }

    #[test]
    fn write_office_gating_env_empty_org_id_skips() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let gating = OfficeGatingInput {
            organization_id: Some("  ".into()), // 空白 → 等同于 None
            activation_token: None,
            office_gating_secret_for_env: None,
            offline_license: None,
        };
        let result = applier.write_office_gating_env(&gating, None).unwrap();
        assert!(result.is_none(), "空白 org_id 应跳过");
    }

    #[tokio::test]
    async fn apply_all_dry_run_with_activation_token_records_provision_command() {
        // dry-run 下 activation_token 存在时 apply_all 应记录「将 provision」命令，不打网络。
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let input = FirstbootApplyInput {
            network: NetworkInput::Dhcp,
            timezone: TimezoneInput::default(),
            locale: LocaleInput::default(),
            llm: LlmInput::Skip,
            identity: IdentityInput::Offline,
            office_gating: OfficeGatingInput {
                organization_id: Some("org-test-dryrun".into()),
                // 🔴 测试占位 token，绝非真 token
                activation_token: Some("test-activation-token-placeholder".into()),
                office_gating_secret_for_env: None,
                offline_license: None,
            },
        };
        let report = applier.apply_all(&input).await;
        // dry-run provision 步应记录意图命令（不触网）。
        assert!(
            applier
                .recorded_commands()
                .iter()
                .any(|c| c.contains("provision_office_credential")),
            "dry-run 应记录 provision 意图命令, cmds={:?}",
            applier.recorded_commands()
        );
        // office_gating_env 步应成功（dry-run 不触网·步骤标记成功）。
        let gating_step = report.steps.iter().find(|s| s.step == "office_gating_env").unwrap();
        assert!(gating_step.success, "dry-run provision 步应成功, error={:?}", gating_step.error);
    }

    #[tokio::test]
    async fn trigger_identity_offline_returns_none() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let r = applier
            .trigger_identity_activation(&IdentityInput::Offline)
            .await
            .unwrap();
        assert!(r.is_none());
    }

    #[tokio::test]
    async fn trigger_identity_register_dry_run_no_network() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let id = IdentityInput::Register {
            agin_endpoint: "https://www.aiagentnet.cloud".into(),
            operator_credential: "op-cred".into(),
            agent_name: None,
        };
        // dry-run 不打网络，返回 Ok(None) + 记录意图命令。
        let r = applier.trigger_identity_activation(&id).await.unwrap();
        assert!(r.is_none());
        assert!(applier
            .recorded_commands()
            .iter()
            .any(|c| c.contains("identity:issue+register")));
    }

    // ── offline license 分支单测 ──────────────────────────────────────────────

    /// dry-run 下 offline_license Some → 走 offline 路径（记录意图命令）+ 不走 EOS 路径。
    /// 验证 offline_license 字段优先于 activation_token 分支。
    #[tokio::test]
    async fn apply_all_dry_run_offline_license_takes_priority_over_eos() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let input = FirstbootApplyInput {
            network: NetworkInput::Dhcp,
            timezone: TimezoneInput::default(),
            locale: LocaleInput::default(),
            llm: LlmInput::Skip,
            identity: IdentityInput::Offline,
            office_gating: OfficeGatingInput {
                organization_id: None,
                activation_token: None,
                office_gating_secret_for_env: None,
                // 🔴 测试占位 license 串，绝非真 license；dry-run 下只测分支路由不验签
                offline_license: Some("DUMMY-OFFLINE-LICENSE-FOR-DRYRUN-TEST".into()),
            },
        };
        let report = applier.apply_all(&input).await;

        // 应有 office_offline_license 步骤（dry-run 下成功）。
        let offline_step = report
            .steps
            .iter()
            .find(|s| s.step == "office_offline_license");
        assert!(
            offline_step.is_some(),
            "应有 office_offline_license 步骤, steps={:?}",
            report.steps.iter().map(|s| &s.step).collect::<Vec<_>>()
        );
        let offline_step = offline_step.unwrap();
        assert!(
            offline_step.success,
            "dry-run offline license 步骤应成功, error={:?}",
            offline_step.error
        );
        // dry-run 下应记录意图命令。
        assert!(
            applier.recorded_commands().iter().any(|c| c.contains("offline_license")),
            "dry-run 应记录 offline_license 意图命令, cmds={:?}",
            applier.recorded_commands()
        );
        // 不应有 office_gating_env 步骤（offline 路径走完后不走 EOS 路径）。
        assert!(
            !report.steps.iter().any(|s| s.step == "office_gating_env"),
            "offline 路径不应产生 office_gating_env 步骤"
        );
        // 总步数 = locale+network+timezone+llm+persist+identity+office_offline_license = 7
        assert_eq!(
            report.steps.len(),
            7,
            "offline 路径步数应为 7, steps={:?}",
            report.steps.iter().map(|s| (&s.step, s.success)).collect::<Vec<_>>()
        );
    }

    /// offline_license None 时仍走原有 EOS 路径（向后兼容不破坏）。
    #[tokio::test]
    async fn apply_all_dry_run_offline_license_none_falls_through_to_eos() {
        let tmp = tempfile::tempdir().unwrap();
        let mut applier = FirstbootApplier::new_dry_run(tmp.path());
        let input = FirstbootApplyInput {
            network: NetworkInput::Dhcp,
            timezone: TimezoneInput::default(),
            locale: LocaleInput::default(),
            llm: LlmInput::Skip,
            identity: IdentityInput::Offline,
            office_gating: OfficeGatingInput {
                organization_id: None,
                activation_token: None,
                office_gating_secret_for_env: None,
                offline_license: None,
            },
        };
        let report = applier.apply_all(&input).await;
        // 不应有 office_offline_license 步骤；应有 office_gating_env（跳过）。
        assert!(
            !report.steps.iter().any(|s| s.step == "office_offline_license"),
            "offline_license None 不应产生 office_offline_license 步骤"
        );
        let eos_step = report.steps.iter().find(|s| s.step == "office_gating_env");
        assert!(eos_step.is_some(), "offline_license None 应走 EOS 路径 office_gating_env");
    }
}
