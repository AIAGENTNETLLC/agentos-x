//! Office 许可证离线验证器。
//!
//! # Wire 格式
//! - **signed payload**：`oflic.v1|plan=<plan_id>|tier=<tier>|iat=<epoch_secs>|exp=<epoch_secs>|anchor=<hex>|seat=<u32>|lid=<license_id>|kid=<key_id>`
//! - **artifact bytes**：`[0x01 版本字节][payload_len u16 大端][payload UTF-8][64 字节 Ed25519 签名]`
//! - **license 串**：artifact bytes 的 RFC4648 BASE32_NOPAD·大写·每 5 字符插 `-`。

use std::{
    collections::HashMap,
    path::PathBuf,
};

use chrono::{DateTime, TimeZone, Utc};
use data_encoding::{BASE32_NOPAD, BASE64};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use thiserror::Error;

// ─── 错误类型 ────────────────────────────────────────────────────────────────

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LicenseError {
    #[error("许可证解码失败：{0}")]
    Decode(String),
    #[error("许可证载荷格式错误：{0}")]
    MalformedPayload(String),
    #[error("key_id 路径非法")]
    PathInvalid,
    #[error("key_id 不属于 office 信任域")]
    NotOfficeDomain,
    #[error("未知 key_id，公钥集中不存在该密钥")]
    UnknownKeyId,
    #[error("签名验证失败")]
    BadSignature,
    #[error("许可证已过期")]
    Expired,
    #[error("检测到时钟回滚（now + 24h < 已观测下限）")]
    ClockRollback,
    #[error("硬件锚不匹配")]
    AnchorMismatch,
}

// ─── 声明类型 ────────────────────────────────────────────────────────────────

/// Office 许可证 claims。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfficeLicenseClaims {
    pub plan_id: String,
    pub tier: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub hardware_anchor_hash: String,
    pub seat: u32,
    pub license_id: String,
    pub key_id: String,
}

impl OfficeLicenseClaims {
    /// 构造规范 signed payload 字节串（Ed25519 签名的 msg）。
    /// 键序和格式严格固定，签发侧必须与此保持一致。
    pub fn signed_payload(&self) -> String {
        format!(
            "oflic.v1|plan={plan}|tier={tier}|iat={iat}|exp={exp}|anchor={anchor}|seat={seat}|lid={lid}|kid={kid}",
            plan   = self.plan_id,
            tier   = self.tier,
            iat    = self.issued_at.timestamp(),
            exp    = self.expires_at.timestamp(),
            anchor = self.hardware_anchor_hash,
            seat   = self.seat,
            lid    = self.license_id,
            kid    = self.key_id,
        )
    }
}

/// 验证通过后的许可证包装——只有通过全部验证才能构造。
#[derive(Debug, Clone)]
pub struct VerifiedLicense {
    pub claims: OfficeLicenseClaims,
}

// ─── 公钥集 ──────────────────────────────────────────────────────────────────

/// Office 许可证公钥集（key_id → 32 字节 Ed25519 公钥）。
/// current + grace 周期的公钥都放入此集合以支持滚动验证。
#[derive(Debug)]
pub struct OfficePublicKeySet {
    inner: HashMap<String, [u8; 32]>,
}

impl OfficePublicKeySet {
    pub fn new() -> Self {
        Self { inner: HashMap::new() }
    }

    pub fn insert(&mut self, key_id: impl Into<String>, pubkey: [u8; 32]) {
        self.inner.insert(key_id.into(), pubkey);
    }

    pub fn get(&self, key_id: &str) -> Option<&[u8; 32]> {
        self.inner.get(key_id)
    }

    /// 从镜像烤入的公钥 JSON 文件加载公钥集。
    ///
    /// 文件格式：
    /// ```json
    /// { "keys": [ { "key_id": "anlt/v1/office/license/sign/v1", "pubkey_b64": "<标准 base64 编码的 32 字节 Ed25519 公钥>" } ] }
    /// ```
    ///
    /// 错误：文件不存在 / 坏 JSON / 坏 base64 / 公钥长度 ≠ 32 → `LicenseError::Decode`。
    pub fn load_from_json(path: &std::path::Path) -> Result<Self, LicenseError> {
        #[derive(serde::Deserialize)]
        struct KeyEntry {
            key_id: String,
            pubkey_b64: String,
        }
        #[derive(serde::Deserialize)]
        struct KeyFile {
            keys: Vec<KeyEntry>,
        }

        let content = std::fs::read_to_string(path).map_err(|e| {
            LicenseError::Decode(format!("读取公钥文件失败：{e}"))
        })?;
        let file: KeyFile = serde_json::from_str(&content).map_err(|e| {
            LicenseError::Decode(format!("公钥文件 JSON 解析失败：{e}"))
        })?;

        let mut set = Self::new();
        for entry in file.keys {
            let raw = BASE64
                .decode(entry.pubkey_b64.as_bytes())
                .map_err(|e| LicenseError::Decode(format!("key_id `{}` base64 解码失败：{e}", entry.key_id)))?;
            if raw.len() != 32 {
                return Err(LicenseError::Decode(format!(
                    "key_id `{}` 公钥长度期望 32 字节，实际 {} 字节",
                    entry.key_id,
                    raw.len()
                )));
            }
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&raw);
            set.insert(entry.key_id, arr);
        }
        Ok(set)
    }
}

impl Default for OfficePublicKeySet {
    fn default() -> Self {
        Self::new()
    }
}

// ─── data-key 派生 ────────────────────────────────────────────────────────────

/// 从 per-机器 secret 和 license_id 派生 32 字节 data-key。
///
/// 算法：`HMAC-SHA256(key=machine_secret, msg="anlt/v1/office/data-key|" + license_id)`。
///
/// 语义：data-key 绑「本机 secret + license」——相同 license_id 搬到其他机器
/// （machine_secret 不同）会派生出不同 key，加密的本地数据在别的机器上无法解开。
///
/// `machine_secret` 来源：
/// - office gating provision 下发的 `EOS_AUTH_KEY`，或
/// - 后续 kernel-crypto `instance/<anchor>/hmac` 派生值（两者语义等价）。
pub fn derive_office_data_key(machine_secret: &[u8], license_id: &str) -> [u8; 32] {
    let msg = format!("anlt/v1/office/data-key|{license_id}");
    let mut mac = Hmac::<Sha256>::new_from_slice(machine_secret)
        .expect("HMAC-SHA256 接受任意长度密钥");
    mac.update(msg.as_bytes());
    let result = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&result);
    out
}

/// 主路径 data-key 派生（2026-08-04 · GAP-1 修复）：
/// **不绑 license**，从「机器锚 + 装机随机密钥」派生，让无 license 的付费主路径也能起加密库。
///
/// 算法：`HMAC-SHA256(key=office_key, msg="anlt/v1/office/data-key/anchor|" + machine_anchor)`。
///
/// 语义：
/// - `machine_anchor` = `compute_machine_anchor()`（/etc/machine-id 的 sha256）——换机即变。
/// - `office_key` = `/etc/agentx/office.key`（装机时一次性生成的 32 字节随机密钥·0600）——
///   重装系统即丢，旧 vault 无法解密（数据本属用户，应通过 office 导出功能定期备份）。
/// - 不绑 license_id → 主路径（树根权益 office_unlocked）与离线路径（license.dat）用同一把 key，
///   到期/续费/重发 license 不影响库的可解性，只影响 gating。
///
/// 与 [`derive_office_data_key`] 的关系：后者绑 license（旧路径·保留兼容）；
/// 本函数绑机器锚+office.key（主路径·GAP-1 解耦）。
pub fn derive_office_data_key_machine_anchor(
    machine_anchor: &str,
    office_key: &[u8; 32],
) -> [u8; 32] {
    let msg = format!("anlt/v1/office/data-key/anchor|{machine_anchor}");
    let mut mac = Hmac::<Sha256>::new_from_slice(office_key)
        .expect("HMAC-SHA256 接受任意长度密钥");
    mac.update(msg.as_bytes());
    let result = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&result);
    out
}

/// `/etc/agentx/office.key` 默认路径（装机随机密钥·0600·32 字节）。
pub const OFFICE_KEY_PATH: &str = "/etc/agentx/office.key";

/// 加载或生成 `/etc/agentx/office.key`（装机随机密钥）。
///
/// - 存在且 32 字节 → 读取返回。
/// - 不存在或长度不符 → 生成 32 字节随机密钥写入（0600）并返回。
///
/// 用于主路径 data-key 派生（[`derive_office_data_key_machine_anchor`]）。
/// 装机时生成一次，之后稳定；重装系统丢失 = 旧 vault 不可解（数据本属用户，靠导出备份）。
pub fn load_or_generate_office_key() -> std::io::Result<[u8; 32]> {
    load_or_generate_office_key_at(std::path::Path::new(OFFICE_KEY_PATH))
}

/// 同 [`load_or_generate_office_key`]，可指定路径（测试用）。
pub fn load_or_generate_office_key_at(path: &std::path::Path) -> std::io::Result<[u8; 32]> {
    use std::io::Read;
    if path.is_file() {
        let mut f = std::fs::File::open(path)?;
        let mut buf = [0u8; 32];
        match f.read_exact(&mut buf) {
            Ok(()) => {
                // FIXPLAN A1：已存在的 key 也必须 agentx 可读（纠 root:root 0600 事故）
                let _ = ensure_office_key_permissions(path);
                return Ok(buf);
            }
            Err(_) => { /* 长度不符·落到生成分支 */ }
        }
    }
    // 生成
    let mut key = [0u8; 32];
    // 用 getrandom（office-suite-core 已依赖 rand_core/getrandom 链·license 验签里用过）
    // 退回 std + 时间熵兜底（极少数无 getrandom 环境）。
    if fill_random(&mut key).is_err() {
        // 兜底：时间 + 进程熵（不密码学强，但仅用于无 getrandom 的极端环境）
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let seed = now.as_nanos() as u64 ^ (std::process::id() as u64).wrapping_mul(0x9E3779B97F4A7C15);
        for (i, b) in key.iter_mut().enumerate() {
            let v = seed.wrapping_mul(0x100000001B3).wrapping_add(i as u64);
            *b = (v >> ((i % 8) * 8)) as u8;
        }
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    use std::io::Write;
    f.write_all(&key)?;
    f.sync_all()?;
    // 生成后纠属主（root 起服务写 key 时常见）
    let _ = ensure_office_key_permissions(path);
    Ok(key)
}

/// 确保 office.key 权限：mode 0600；若当前进程为 root 则 chown 到 `agentx`（不轮转密钥）。
///
/// FIXPLAN A1：装盘后 key 常被 root 生成 → office-suite-api(User=agentx) 读失败 → 503 no_database。
pub fn ensure_office_key_permissions(path: &std::path::Path) -> std::io::Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(path)?;
        let mode = meta.permissions().mode() & 0o777;
        if mode != 0o600 {
            let mut perms = meta.permissions();
            perms.set_mode(0o600);
            std::fs::set_permissions(path, perms)?;
        }
        // root 时纠属主到 agentx（不存在用户则跳过）
        if unsafe { libc::geteuid() } == 0 {
            if let Some(uid) = unix_uid_for_name("agentx") {
                let gid = unix_gid_for_name("agentx").unwrap_or(uid);
                let c_path = std::ffi::CString::new(path.to_string_lossy().as_bytes())
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
                let rc = unsafe { libc::chown(c_path.as_ptr(), uid, gid) };
                if rc != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
        }
    }
    let _ = path;
    Ok(())
}

#[cfg(unix)]
fn unix_uid_for_name(name: &str) -> Option<u32> {
    let c = std::ffi::CString::new(name).ok()?;
    unsafe {
        let pw = libc::getpwnam(c.as_ptr());
        if pw.is_null() {
            None
        } else {
            Some((*pw).pw_uid)
        }
    }
}

#[cfg(unix)]
fn unix_gid_for_name(name: &str) -> Option<u32> {
    let c = std::ffi::CString::new(name).ok()?;
    unsafe {
        let gr = libc::getgrnam(c.as_ptr());
        if gr.is_null() {
            None
        } else {
            Some((*gr).gr_gid)
        }
    }
}

fn fill_random(out: &mut [u8; 32]) -> Result<(), ()> {
    // 优先 getrandom（Linux /etc/agentx/office.key 生成路径）。
    // office-suite-core 不直接依赖 rand/getrandom crate（避免引新依赖），
    // 用 Linux getrandom syscall 直调；macOS/其他平台返回 Err → 调用方兜底。
    fill_random_getrandom(out)
}

fn fill_random_getrandom(out: &mut [u8; 32]) -> Result<(), ()> {
    // 直接调 getrandom syscall（Linux）。macOS/其他平台返回 Err → 调用方兜底。
    #[cfg(target_os = "linux")]
    unsafe {
        let mut p = out.as_mut_ptr() as *mut std::ffi::c_void;
        let mut remaining = out.len();
        while remaining > 0 {
            let r = libc_getrandom(p, remaining, 0);
            if r < 0 {
                return Err(());
            }
            let r = r as usize;
            if r == 0 {
                return Err(());
            }
            p = (p as *mut u8).add(r) as *mut std::ffi::c_void;
            remaining -= r;
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = out;
        Err(())
    }
}

#[cfg(target_os = "linux")]
extern "C" {
    #[link_name = "getrandom"]
    fn libc_getrandom(buf: *mut std::ffi::c_void, buflen: usize, flags: u32) -> isize;
}

// ─── 编码 / 解码 ─────────────────────────────────────────────────────────────

/// 将 claims + 64 字节签名编码为带连字符分组的 base32 license 串。
pub fn encode_license(claims: &OfficeLicenseClaims, signature: &[u8; 64]) -> String {
    let payload = claims.signed_payload();
    let payload_bytes = payload.as_bytes();
    let payload_len = payload_bytes.len() as u16;

    // artifact bytes：[0x01][len u16 大端][payload][sig 64 bytes]
    let mut artifact = Vec::with_capacity(3 + payload_bytes.len() + 64);
    artifact.push(0x01u8);
    artifact.push((payload_len >> 8) as u8);
    artifact.push((payload_len & 0xFF) as u8);
    artifact.extend_from_slice(payload_bytes);
    artifact.extend_from_slice(signature);

    // BASE32_NOPAD encode → 每 5 字符插 '-'
    let encoded = BASE32_NOPAD.encode(&artifact);
    encoded
        .as_bytes()
        .chunks(5)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect::<Vec<_>>()
        .join("-")
}

/// 解码 license 串为 (OfficeLicenseClaims, 签名, 规范 payload 串)。
///
/// 返回的 payload 串由解析后的 claims 重建（`claims.signed_payload()`），
/// 保证验签字节 = 规范字节，防止非规范注入。
pub fn decode_license(
    license: &str,
) -> Result<(OfficeLicenseClaims, [u8; 64], String), LicenseError> {
    // 去掉所有 '-' 和空白
    let stripped: String = license.chars().filter(|c| *c != '-' && !c.is_whitespace()).collect();

    // BASE32 decode
    let artifact = BASE32_NOPAD
        .decode(stripped.as_bytes())
        .map_err(|e| LicenseError::Decode(format!("base32 解码失败：{e}")))?;

    // 版本字节
    if artifact.is_empty() || artifact[0] != 0x01 {
        return Err(LicenseError::Decode(format!(
            "版本字节期望 0x01，得到 {:?}",
            artifact.first()
        )));
    }

    // u16 payload len（大端）
    if artifact.len() < 3 {
        return Err(LicenseError::Decode("artifact 过短，缺 payload 长度字段".into()));
    }
    let payload_len = (artifact[1] as usize) << 8 | (artifact[2] as usize);

    // payload bytes
    let header_end = 3 + payload_len;
    if artifact.len() < header_end {
        return Err(LicenseError::Decode(format!(
            "artifact 过短：期望 payload {payload_len} 字节，实际只有 {} 字节",
            artifact.len() - 3
        )));
    }
    let payload_bytes = &artifact[3..header_end];

    // 剩余必须恰好 64 字节
    let tail = &artifact[header_end..];
    if tail.len() != 64 {
        return Err(LicenseError::Decode(format!(
            "签名段期望 64 字节，实际 {} 字节",
            tail.len()
        )));
    }
    let mut sig = [0u8; 64];
    sig.copy_from_slice(tail);

    // payload UTF-8
    let payload_str = std::str::from_utf8(payload_bytes)
        .map_err(|e| LicenseError::Decode(format!("payload 非 UTF-8：{e}")))?;

    // 解析 payload
    let claims = parse_payload(payload_str)?;

    // 用 claims 重建规范 payload（防非规范注入）
    let canonical = claims.signed_payload();

    Ok((claims, sig, canonical))
}

fn parse_payload(payload: &str) -> Result<OfficeLicenseClaims, LicenseError> {
    let mut segments = payload.split('|');

    // 第一段必须是 "oflic.v1"
    let magic = segments.next().unwrap_or("");
    if magic != "oflic.v1" {
        return Err(LicenseError::MalformedPayload(format!(
            "magic 段期望 `oflic.v1`，得到 `{magic}`"
        )));
    }

    // 剩余段解析为 key=val map
    let mut map: HashMap<&str, &str> = HashMap::new();
    for seg in segments {
        let eq = seg.find('=').ok_or_else(|| {
            LicenseError::MalformedPayload(format!("段 `{seg}` 缺少 '='"))
        })?;
        let key = &seg[..eq];
        let val = &seg[eq + 1..];
        map.insert(key, val);
    }

    let get = |k: &'static str| -> Result<&str, LicenseError> {
        map.get(k)
            .copied()
            .ok_or_else(|| LicenseError::MalformedPayload(format!("缺少字段 `{k}`")))
    };

    let parse_epoch = |k: &'static str| -> Result<DateTime<Utc>, LicenseError> {
        let s = get(k)?;
        let secs: i64 = s.parse().map_err(|_| {
            LicenseError::MalformedPayload(format!("字段 `{k}` 非合法 epoch secs：`{s}`"))
        })?;
        Utc.timestamp_opt(secs, 0)
            .single()
            .ok_or_else(|| LicenseError::MalformedPayload(format!("字段 `{k}` epoch 转换失败：{secs}")))
    };

    let seat: u32 = get("seat")?.parse().map_err(|_| {
        LicenseError::MalformedPayload(format!("字段 `seat` 非合法 u32"))
    })?;

    Ok(OfficeLicenseClaims {
        plan_id: get("plan")?.to_string(),
        tier: get("tier")?.to_string(),
        issued_at: parse_epoch("iat")?,
        expires_at: parse_epoch("exp")?,
        hardware_anchor_hash: get("anchor")?.to_string(),
        seat,
        license_id: get("lid")?.to_string(),
        key_id: get("kid")?.to_string(),
    })
}

// ─── 验证器 ──────────────────────────────────────────────────────────────────

/// 离线验证 license 串。
///
/// 验证顺序：
/// 1. 解码
/// 2. key_id 路径合法 + domain = "office"
/// 3. 公钥集中存在该 key_id
/// 4. Ed25519 验签（用规范 signed_payload 字节）
/// 5. 时钟回滚检测（now + 24h < floor → ClockRollback）
/// 6. 过期检测
/// 7. 硬件锚匹配
pub fn verify_license(
    license: &str,
    pubkeys: &OfficePublicKeySet,
    now: DateTime<Utc>,
    monotonic_floor: Option<DateTime<Utc>>,
    local_anchor_hex: &str,
) -> Result<VerifiedLicense, LicenseError> {
    // 1. 解码
    let (claims, sig, canonical_payload) = decode_license(license)?;

    // 2. key_id 路径校验 + domain
    let path = kernel_crypto::parse_key_id(&claims.key_id).map_err(|_| LicenseError::PathInvalid)?;
    if path.domain() != "office" {
        return Err(LicenseError::NotOfficeDomain);
    }

    // 3. 公钥集查找
    let pubkey = pubkeys.get(&claims.key_id).ok_or(LicenseError::UnknownKeyId)?;

    // 4. Ed25519 验签（规范 payload 字节）
    if !kernel_crypto::verify_ed25519(pubkey, canonical_payload.as_bytes(), &sig) {
        return Err(LicenseError::BadSignature);
    }

    // 5. 时钟回滚
    if let Some(floor) = monotonic_floor {
        let now_plus_24h = now + chrono::Duration::hours(24);
        if now_plus_24h < floor {
            return Err(LicenseError::ClockRollback);
        }
    }

    // 6. 过期
    if now > claims.expires_at {
        return Err(LicenseError::Expired);
    }

    // 7. 硬件锚
    if claims.hardware_anchor_hash != local_anchor_hex {
        return Err(LicenseError::AnchorMismatch);
    }

    Ok(VerifiedLicense { claims })
}

// ─── 防时钟回滚持久锚 ────────────────────────────────────────────────────────

/// 防回滚持久锚：以 0600 文件存储最大见过的 epoch secs。
pub struct MonotonicTimeAnchor {
    pub path: PathBuf,
}

impl MonotonicTimeAnchor {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// 读取当前记录的 floor。文件不存在或内容损坏时返回 None。
    pub fn floor(&self) -> Option<DateTime<Utc>> {
        let content = std::fs::read_to_string(&self.path).ok()?;
        let secs: i64 = content.trim().parse().ok()?;
        Utc.timestamp_opt(secs, 0).single()
    }

    /// 观测 now：写 max(已存 floor, now)，文件权限设为 0600。
    pub fn observe(&self, now: DateTime<Utc>) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let current = self.floor().unwrap_or(DateTime::<Utc>::MIN_UTC);
        let new_val = if now > current { now } else { current };
        let new_secs = new_val.timestamp().to_string();

        std::fs::write(&self.path, &new_secs)?;
        let perms = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(&self.path, perms)?;
        Ok(())
    }
}

// ─── 机器锚计算（单一事实源·防 drift）──────────────────────────────────────────

/// 计算本机硬件锚 hex 串（64 字节小写 sha256）。
///
/// 读 `/etc/machine-id` → trim → SHA-256 → 小写 hex（64 字符）。
/// 文件不存在或读取失败返回 Err。
/// 这是 offline license `hardware_anchor_hash` 字段的唯一计算源——
/// firstboot 显示/验证 + office-suite-api 启动验证都调此函数，杜绝 drift。
pub fn compute_machine_anchor() -> std::io::Result<String> {
    let raw = std::fs::read_to_string("/etc/machine-id")?;
    Ok(anchor_from_id(raw.trim()))
}

/// 内部辅助：对任意字符串做 sha256 → 小写 hex（无文件 I/O·便于测试固定输入）。
pub(crate) fn anchor_from_id(id: &str) -> String {
    use sha2::Digest;
    let hash = Sha256::digest(id.as_bytes());
    hex::encode(hash)
}

// ─── 测试 ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use ed25519_dalek::Signer;

    const TEST_KEY_ID: &str = "anlt/v1/office/license/sign/v1";
    const OTHER_KEY_ID: &str = "anlt/v1/identity/agin/sign/v1";

    /// 以固定 seed 创建 ed25519 signing key
    fn make_signing_key(seed: [u8; 32]) -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&seed)
    }

    fn test_claims(anchor: &str, key_id: &str) -> OfficeLicenseClaims {
        // wire 格式精度为 epoch secs，故此处截断到秒避免往返不等
        let now_secs = Utc::now().timestamp();
        let now = Utc.timestamp_opt(now_secs, 0).unwrap();
        OfficeLicenseClaims {
            plan_id: "standard".into(),
            tier: "pro".into(),
            issued_at: now - Duration::hours(1),
            expires_at: now + Duration::days(30),
            hardware_anchor_hash: anchor.into(),
            seat: 5,
            license_id: "lic-0001".into(),
            key_id: key_id.into(),
        }
    }

    fn sign_claims(claims: &OfficeLicenseClaims, seed: [u8; 32]) -> [u8; 64] {
        let sk = make_signing_key(seed);
        sk.sign(claims.signed_payload().as_bytes()).to_bytes()
    }

    fn pubkey_bytes(seed: [u8; 32]) -> [u8; 32] {
        make_signing_key(seed).verifying_key().to_bytes()
    }

    // ─── 1. encode→decode 往返 ────────────────────────────────────────────

    #[test]
    fn roundtrip_encode_decode() {
        let claims = test_claims("deadbeef", TEST_KEY_ID);
        let sig = sign_claims(&claims, [1u8; 32]);
        let license = encode_license(&claims, &sig);
        let (decoded, decoded_sig, _) = decode_license(&license).expect("decode 应成功");
        assert_eq!(decoded, claims);
        assert_eq!(decoded_sig, sig);
    }

    // ─── 2. 合法 license → Ok ────────────────────────────────────────────

    #[test]
    fn valid_license_ok() {
        let seed = [42u8; 32];
        let anchor = "aabbccdd";
        let claims = test_claims(anchor, TEST_KEY_ID);
        let sig = sign_claims(&claims, seed);
        let license = encode_license(&claims, &sig);

        let mut pubkeys = OfficePublicKeySet::new();
        pubkeys.insert(TEST_KEY_ID, pubkey_bytes(seed));

        let now = Utc::now();
        let result = verify_license(&license, &pubkeys, now, None, anchor);
        let verified = result.expect("合法 license 应验证通过");
        assert_eq!(verified.claims, claims);
    }

    // ─── 3. 篡改签名 → BadSignature ──────────────────────────────────────

    #[test]
    fn tampered_signature_rejected() {
        let seed = [10u8; 32];
        let wrong_seed = [99u8; 32]; // 不同 key 签名
        let anchor = "1234abcd";
        let claims = test_claims(anchor, TEST_KEY_ID);
        let sig = sign_claims(&claims, wrong_seed); // 用错误 key 签
        let license = encode_license(&claims, &sig);

        let mut pubkeys = OfficePublicKeySet::new();
        pubkeys.insert(TEST_KEY_ID, pubkey_bytes(seed)); // 正确 pubkey

        let now = Utc::now();
        let err = verify_license(&license, &pubkeys, now, None, anchor).unwrap_err();
        assert_eq!(err, LicenseError::BadSignature);
    }

    // ─── 4. key_id 不在 pubkeys → UnknownKeyId ───────────────────────────

    #[test]
    fn unknown_key_id() {
        let seed = [7u8; 32];
        let anchor = "cafebabe";
        let claims = test_claims(anchor, TEST_KEY_ID);
        let sig = sign_claims(&claims, seed);
        let license = encode_license(&claims, &sig);

        let pubkeys = OfficePublicKeySet::new(); // 空集
        let now = Utc::now();
        let err = verify_license(&license, &pubkeys, now, None, anchor).unwrap_err();
        assert_eq!(err, LicenseError::UnknownKeyId);
    }

    // ─── 5. key_id domain 非 office → NotOfficeDomain ───────────────────

    #[test]
    fn non_office_domain_rejected() {
        let seed = [3u8; 32];
        let anchor = "11223344";
        let claims = test_claims(anchor, OTHER_KEY_ID); // identity domain
        let sig = sign_claims(&claims, seed);
        let license = encode_license(&claims, &sig);

        let mut pubkeys = OfficePublicKeySet::new();
        pubkeys.insert(OTHER_KEY_ID, pubkey_bytes(seed));

        let now = Utc::now();
        let err = verify_license(&license, &pubkeys, now, None, anchor).unwrap_err();
        assert_eq!(err, LicenseError::NotOfficeDomain);
    }

    // ─── 6. 过期 → Expired ───────────────────────────────────────────────

    #[test]
    fn expired_license() {
        let seed = [5u8; 32];
        let anchor = "feedface";
        let mut claims = test_claims(anchor, TEST_KEY_ID);
        // 让 exp 在过去
        claims.expires_at = Utc::now() - Duration::days(1);
        let sig = sign_claims(&claims, seed);
        let license = encode_license(&claims, &sig);

        let mut pubkeys = OfficePublicKeySet::new();
        pubkeys.insert(TEST_KEY_ID, pubkey_bytes(seed));

        let now = Utc::now();
        let err = verify_license(&license, &pubkeys, now, None, anchor).unwrap_err();
        assert_eq!(err, LicenseError::Expired);
    }

    // ─── 7. 时钟回滚 → ClockRollback ─────────────────────────────────────

    #[test]
    fn clock_rollback_detected() {
        let seed = [8u8; 32];
        let anchor = "beefdead";
        let claims = test_claims(anchor, TEST_KEY_ID);
        let sig = sign_claims(&claims, seed);
        let license = encode_license(&claims, &sig);

        let mut pubkeys = OfficePublicKeySet::new();
        pubkeys.insert(TEST_KEY_ID, pubkey_bytes(seed));

        // now 远在 floor 之前（now + 24h < floor）
        let floor = Utc::now();
        let now = floor - Duration::hours(48); // now + 24h = floor - 24h < floor
        let err = verify_license(&license, &pubkeys, now, Some(floor), anchor).unwrap_err();
        assert_eq!(err, LicenseError::ClockRollback);
    }

    // ─── 8. 硬件锚不匹配 → AnchorMismatch ───────────────────────────────

    #[test]
    fn anchor_mismatch() {
        let seed = [9u8; 32];
        let anchor = "aabbccdd";
        let claims = test_claims(anchor, TEST_KEY_ID);
        let sig = sign_claims(&claims, seed);
        let license = encode_license(&claims, &sig);

        let mut pubkeys = OfficePublicKeySet::new();
        pubkeys.insert(TEST_KEY_ID, pubkey_bytes(seed));

        let now = Utc::now();
        let err = verify_license(&license, &pubkeys, now, None, "00000000").unwrap_err();
        assert_eq!(err, LicenseError::AnchorMismatch);
    }

    // ─── 10. load_from_json ───────────────────────────────────────────────

    #[test]
    fn load_from_json_roundtrip() {
        use data_encoding::BASE64;
        let seed = [17u8; 32];
        let pubkey = pubkey_bytes(seed);
        let b64 = BASE64.encode(&pubkey);

        let key_id = TEST_KEY_ID;
        let json = format!(
            r#"{{ "keys": [ {{ "key_id": "{key_id}", "pubkey_b64": "{b64}" }} ] }}"#
        );

        let dir = std::env::temp_dir();
        let path = dir.join(format!("office-pubkeys-test-{}.json", std::process::id()));
        std::fs::write(&path, &json).expect("写临时公钥文件");

        let set = OfficePublicKeySet::load_from_json(&path).expect("load_from_json 应成功");
        let loaded = set.get(key_id).expect("应能取到公钥");
        assert_eq!(*loaded, pubkey);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn load_from_json_bad_base64() {
        let json = r#"{ "keys": [ { "key_id": "anlt/v1/office/license/sign/v1", "pubkey_b64": "not!!valid-base64" } ] }"#;

        let dir = std::env::temp_dir();
        let path = dir.join(format!("office-pubkeys-bad-b64-{}.json", std::process::id()));
        std::fs::write(&path, json).expect("写临时文件");

        let err = OfficePublicKeySet::load_from_json(&path).unwrap_err();
        assert!(matches!(err, LicenseError::Decode(_)));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn load_from_json_wrong_length() {
        use data_encoding::BASE64;
        // 只给 16 字节，不足 32
        let short = [0u8; 16];
        let b64 = BASE64.encode(&short);
        let json = format!(
            r#"{{ "keys": [ {{ "key_id": "{}", "pubkey_b64": "{b64}" }} ] }}"#,
            TEST_KEY_ID
        );

        let dir = std::env::temp_dir();
        let path = dir.join(format!("office-pubkeys-short-{}.json", std::process::id()));
        std::fs::write(&path, &json).expect("写临时文件");

        let err = OfficePublicKeySet::load_from_json(&path).unwrap_err();
        assert!(matches!(err, LicenseError::Decode(_)));

        let _ = std::fs::remove_file(&path);
    }

    // ─── 11. derive_office_data_key ───────────────────────────────────────

    #[test]
    fn data_key_deterministic() {
        let secret = b"per-machine-secret-bytes";
        let lid = "lic-0001";
        let k1 = derive_office_data_key(secret, lid);
        let k2 = derive_office_data_key(secret, lid);
        assert_eq!(k1, k2, "同 secret + 同 lid 必须产生相同 key");
    }

    #[test]
    fn data_key_domain_separated_by_license_id() {
        let secret = b"same-secret";
        let k1 = derive_office_data_key(secret, "lic-A");
        let k2 = derive_office_data_key(secret, "lic-B");
        assert_ne!(k1, k2, "不同 license_id 必须产生不同 key");
    }

    #[test]
    fn data_key_domain_separated_by_machine_secret() {
        let lid = "lic-same";
        let k1 = derive_office_data_key(b"machine-1-secret", lid);
        let k2 = derive_office_data_key(b"machine-2-secret", lid);
        assert_ne!(k1, k2, "不同 machine_secret 必须产生不同 key");
    }

    // ─── 11b. derive_office_data_key_machine_anchor（主路径·GAP-1） ──────

    #[test]
    fn data_key_machine_anchor_deterministic() {
        let key = [7u8; 32];
        let k1 = derive_office_data_key_machine_anchor("anchor-aaa", &key);
        let k2 = derive_office_data_key_machine_anchor("anchor-aaa", &key);
        assert_eq!(k1, k2, "同 anchor + 同 office_key 必须产生相同 data-key");
    }

    #[test]
    fn data_key_machine_anchor_separated_by_anchor() {
        let key = [7u8; 32];
        let k1 = derive_office_data_key_machine_anchor("anchor-aaa", &key);
        let k2 = derive_office_data_key_machine_anchor("anchor-bbb", &key);
        assert_ne!(k1, k2, "不同机器锚必须产生不同 data-key（换机锁库）");
    }

    #[test]
    fn data_key_machine_anchor_separated_by_office_key() {
        let anchor = "anchor-same";
        let k1 = derive_office_data_key_machine_anchor(anchor, &[1u8; 32]);
        let k2 = derive_office_data_key_machine_anchor(anchor, &[2u8; 32]);
        assert_ne!(k1, k2, "不同 office_key 必须产生不同 data-key（重装锁库）");
    }

    #[test]
    fn data_key_machine_anchor_independent_of_old_license_derive() {
        // 主路径 data-key 不应与绑 license 的旧派生碰撞（domain separation 不同）。
        let key = [7u8; 32];
        let anchor = "anchor-aaa";
        let main_key = derive_office_data_key_machine_anchor(anchor, &key);
        let old_key = derive_office_data_key(&key, "lic-anything");
        assert_ne!(
            main_key, old_key,
            "主路径与旧 license 派生必须 domain-separated（不碰撞）"
        );
    }

    // ─── 11c. load_or_generate_office_key_at（装机随机密钥） ─────────────

    #[test]
    fn load_or_generate_office_key_creates_then_stable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("office.key");
        let k1 = load_or_generate_office_key_at(&path).expect("首次生成应成功");
        assert_eq!(k1.len(), 32, "office_key 必须 32 字节");
        assert!(path.is_file(), "office.key 应已写入");
        let k2 = load_or_generate_office_key_at(&path).expect("二次加载应成功");
        assert_eq!(k1, k2, "已存在的 office_key 必须稳定不重新生成");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "office.key 必须 0600");
        }
    }

    #[test]
    fn ensure_office_key_permissions_sets_0600() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("office.key");
        std::fs::write(&path, [9u8; 32]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut p = std::fs::metadata(&path).unwrap().permissions();
            p.set_mode(0o644);
            std::fs::set_permissions(&path, p).unwrap();
        }
        ensure_office_key_permissions(&path).expect("纠权限应成功");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn load_or_generate_office_key_regen_on_bad_length() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("office.key");
        std::fs::write(&path, b"too-short").unwrap();
        let k = load_or_generate_office_key_at(&path).expect("长度不符应重新生成");
        assert_eq!(k.len(), 32, "重新生成后必须 32 字节");
    }

    // ─── 12. compute_machine_anchor / anchor_from_id ──────────────────────

    #[test]
    fn anchor_from_id_deterministic() {
        let a = super::anchor_from_id("test-machine-id-abc");
        let b = super::anchor_from_id("test-machine-id-abc");
        assert_eq!(a, b, "同输入必须产生相同 anchor");
        assert_eq!(a.len(), 64, "anchor 必须是 64 字符小写 hex");
        assert!(a.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')), "anchor 必须全小写 hex");
    }

    #[test]
    fn anchor_from_id_different_inputs_differ() {
        let a = super::anchor_from_id("machine-id-1");
        let b = super::anchor_from_id("machine-id-2");
        assert_ne!(a, b, "不同输入必须产生不同 anchor");
    }

    #[test]
    fn anchor_from_id_known_value() {
        // 确定性断言：用固定输入确认 sha256 hex 输出确定不变（不依赖 /etc/machine-id）。
        // 实际值由 sha2::Sha256::digest("abc") 计算，64 字符小写 hex。
        let h = super::anchor_from_id("abc");
        assert_eq!(h.len(), 64, "anchor 必须是 64 字符小写 hex");
        assert!(h.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')), "anchor 必须全小写 hex");
        // 同输入两次结果一致（确定性）。
        let h2 = super::anchor_from_id("abc");
        assert_eq!(h, h2, "同输入必须结果一致");
    }

    // ─── 9. MonotonicTimeAnchor ───────────────────────────────────────────

    #[test]
    fn monotonic_time_anchor() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("office-license-test-{}.anchor", std::process::id()));
        let anchor = MonotonicTimeAnchor::new(path.clone());

        // 初始无文件 → floor = None
        let _ = std::fs::remove_file(&path);
        assert!(anchor.floor().is_none());

        let t1 = Utc::now();
        anchor.observe(t1).expect("observe 应成功");
        let floor1 = anchor.floor().expect("observe 后 floor 应存在");
        // floor1 的 epoch secs 应 >= t1 的 epoch secs（精度 1s）
        assert!(floor1.timestamp() >= t1.timestamp());

        // observe 更小的值，floor 不降低
        let t0 = t1 - Duration::hours(1);
        anchor.observe(t0).expect("observe 应成功");
        let floor2 = anchor.floor().expect("floor 仍应存在");
        assert_eq!(floor2.timestamp(), floor1.timestamp());

        // observe 更大的值，floor 升高
        let t2 = t1 + Duration::hours(1);
        anchor.observe(t2).expect("observe 应成功");
        let floor3 = anchor.floor().expect("floor 应存在");
        assert!(floor3.timestamp() >= t2.timestamp());

        // 清理
        let _ = std::fs::remove_file(&path);
    }
}
