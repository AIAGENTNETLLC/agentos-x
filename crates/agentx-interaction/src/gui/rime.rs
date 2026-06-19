//! 中文输入法引擎 —— 嵌入 **librime**（fcitx5 / ibus / 鼠须管背后那个成熟引擎）。
//!
//! 为什么不手搓：librime 自带分词、联想、全套快捷键（空格选词 / 数字选词 / 标点自动转中文 /
//! 翻页 / 引号配对…），这些都由引擎内部处理，我们只负责「喂键 + 取在途文本/候选/上屏文本」。
//!
//! 为什么能进我们的自渲染 GUI：fcitx5/ibus 是**输入法框架**（要 wl_text_input / IBus 协议 +
//! 外部 compositor），插不进自渲染栈；但 librime 是它们共用的**引擎库**（纯 C 库），可进程内嵌。
//!
//! 加载方式：**dlopen 动态加载 librime.so.1（libloading）+ 优雅降级**——
//! 库缺失 / 初始化失败时 `new()` 返回 `None`，GUI 退回英文直通，绝不让输入法把系统拖垮。
//!
//! 仅 Linux（自渲染 GUI 本就 linux-only）。

#![cfg(target_os = "linux")]

use libloading::Library;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};

type RimeSessionId = usize; // rime_api.h: typedef uintptr_t RimeSessionId
type RimeBool = c_int; // rime_api.h: typedef int Bool

// ─── rime_api.h 结构体精确复刻（#[repr(C)]·布局必须 byte-exact）───────────────

#[repr(C)]
struct RimeTraits {
    data_size: c_int,
    shared_data_dir: *const c_char,
    user_data_dir: *const c_char,
    distribution_name: *const c_char,
    distribution_code_name: *const c_char,
    distribution_version: *const c_char,
    app_name: *const c_char,
    modules: *const *const c_char,
    min_log_level: c_int,
    log_dir: *const c_char,
    prebuilt_data_dir: *const c_char,
    staging_dir: *const c_char,
}

#[repr(C)]
struct RimeComposition {
    length: c_int,
    cursor_pos: c_int,
    sel_start: c_int,
    sel_end: c_int,
    preedit: *mut c_char,
}

#[repr(C)]
struct RimeCandidate {
    text: *mut c_char,
    comment: *mut c_char,
    reserved: *mut c_void,
}

#[repr(C)]
struct RimeMenu {
    page_size: c_int,
    page_no: c_int,
    is_last_page: RimeBool,
    highlighted_candidate_index: c_int,
    num_candidates: c_int,
    candidates: *mut RimeCandidate,
    select_keys: *mut c_char,
}

#[repr(C)]
struct RimeCommit {
    data_size: c_int,
    text: *mut c_char,
}

#[repr(C)]
struct RimeContext {
    data_size: c_int,
    composition: RimeComposition,
    menu: RimeMenu,
    commit_text_preview: *mut c_char,
    select_labels: *mut *mut c_char,
}

// RIME_STRUCT_INIT(Type, var)：data_size = sizeof(Type) - sizeof(data_size)
fn struct_init_size<T>() -> c_int {
    (std::mem::size_of::<T>() - std::mem::size_of::<c_int>()) as c_int
}

// ─── librime 导出函数签名（dlopen 直取符号）──────────────────────────────────

type FnSetup = unsafe extern "C" fn(*mut RimeTraits);
type FnInitialize = unsafe extern "C" fn(*mut RimeTraits);
type FnStartMaintenance = unsafe extern "C" fn(RimeBool) -> RimeBool;
type FnJoinMaintenance = unsafe extern "C" fn();
type FnCreateSession = unsafe extern "C" fn() -> RimeSessionId;
type FnDestroySession = unsafe extern "C" fn(RimeSessionId) -> RimeBool;
type FnSelectSchema = unsafe extern "C" fn(RimeSessionId, *const c_char) -> RimeBool;
type FnProcessKey = unsafe extern "C" fn(RimeSessionId, c_int, c_int) -> RimeBool;
type FnGetContext = unsafe extern "C" fn(RimeSessionId, *mut RimeContext) -> RimeBool;
type FnFreeContext = unsafe extern "C" fn(*mut RimeContext) -> RimeBool;
type FnGetCommit = unsafe extern "C" fn(RimeSessionId, *mut RimeCommit) -> RimeBool;
type FnFreeCommit = unsafe extern "C" fn(*mut RimeCommit) -> RimeBool;
type FnClearComposition = unsafe extern "C" fn(RimeSessionId);

// ─── X11 keysym 常量（RimeProcessKey 的 keycode 用 X11 keysym 约定）───────────
// ASCII 可见字符 keysym == 其 ASCII 码；功能键用 0xff?? 段。
pub const XK_BACKSPACE: i32 = 0xff08;
pub const XK_RETURN: i32 = 0xff0d;
pub const XK_ESCAPE: i32 = 0xff1b;
pub const XK_LEFT: i32 = 0xff51;
pub const XK_UP: i32 = 0xff52;
pub const XK_RIGHT: i32 = 0xff53;
pub const XK_DOWN: i32 = 0xff54;
pub const XK_PAGE_UP: i32 = 0xff55;
pub const XK_PAGE_DOWN: i32 = 0xff56;

// ─── RimeProcessKey 的修饰键 mask（X11/IBus 约定·rime_api.h modifiers）─────────
// 必须把真实修饰键传给引擎，否则 Ctrl 组合键会被当成普通字母吃掉（Ctrl+C→打"c"），
// 引擎内置的 ascii_composer/key_binder 才能正确放行 Ctrl 组合（返回 false→调用方走快捷键）。
pub const RIME_SHIFT_MASK: i32 = 1 << 0;
pub const RIME_CONTROL_MASK: i32 = 1 << 2;
pub const RIME_ALT_MASK: i32 = 1 << 3;
pub const RIME_RELEASE_MASK: i32 = 1 << 30;

/// librime 引擎封装（dlopen + 单会话）。`_lib` 必须随结构体存活（最后 drop），
/// 否则 .so 卸载后函数指针悬空。
pub struct RimeEngine {
    /// 中英开关：false = 英文直通（不喂 rime·调用方原样插字符）。
    enabled: bool,
    session: RimeSessionId,
    f_process: FnProcessKey,
    f_getctx: FnGetContext,
    f_freectx: FnFreeContext,
    f_getcommit: FnGetCommit,
    f_freecommit: FnFreeCommit,
    f_clear: FnClearComposition,
    // 持有库句柄保持 .so 加载（放最后·最后析构）。
    _lib: Library,
}

impl RimeEngine {
    /// 尝试加载并初始化 librime。失败（库缺失 / 初始化失败 / 无会话）返回 None（降级）。
    pub fn new() -> Option<RimeEngine> {
        // SAFETY: 全程 dlopen 的 C FFI；失败路径都返回 None，不 panic。
        unsafe {
            let lib = Library::new("librime.so.1")
                .or_else(|_| Library::new("librime.so"))
                .ok()?;

            // 取符号（任一缺失即降级）。
            let f_setup: FnSetup = *lib.get(b"RimeSetup\0").ok()?;
            let f_init: FnInitialize = *lib.get(b"RimeInitialize\0").ok()?;
            let f_maint: FnStartMaintenance = *lib.get(b"RimeStartMaintenance\0").ok()?;
            let f_join: FnJoinMaintenance = *lib.get(b"RimeJoinMaintenanceThread\0").ok()?;
            let f_create: FnCreateSession = *lib.get(b"RimeCreateSession\0").ok()?;
            let f_select: FnSelectSchema = *lib.get(b"RimeSelectSchema\0").ok()?;
            let f_process: FnProcessKey = *lib.get(b"RimeProcessKey\0").ok()?;
            let f_getctx: FnGetContext = *lib.get(b"RimeGetContext\0").ok()?;
            let f_freectx: FnFreeContext = *lib.get(b"RimeFreeContext\0").ok()?;
            let f_getcommit: FnGetCommit = *lib.get(b"RimeGetCommit\0").ok()?;
            let f_freecommit: FnFreeCommit = *lib.get(b"RimeFreeCommit\0").ok()?;
            let f_clear: FnClearComposition = *lib.get(b"RimeClearComposition\0").ok()?;

            // user_data_dir 需可写（rime 编译/缓存 schema 到 build/）。
            let user_dir = "/var/lib/agentx/rime";
            let _ = std::fs::create_dir_all(user_dir);

            let shared = CString::new("/usr/share/rime-data").ok()?;
            let user = CString::new(user_dir).ok()?;
            let dist_name = CString::new("AgentOS X").ok()?;
            let dist_code = CString::new("agentx").ok()?;
            let dist_ver = CString::new("1.0").ok()?;
            let app = CString::new("rime.agentx").ok()?;
            let log_dir = CString::new("/tmp").ok()?;

            let mut traits = RimeTraits {
                data_size: struct_init_size::<RimeTraits>(),
                shared_data_dir: shared.as_ptr(),
                user_data_dir: user.as_ptr(),
                distribution_name: dist_name.as_ptr(),
                distribution_code_name: dist_code.as_ptr(),
                distribution_version: dist_ver.as_ptr(),
                app_name: app.as_ptr(),
                modules: std::ptr::null(),
                min_log_level: 3, // 仅 FATAL（少噪声）
                log_dir: log_dir.as_ptr(),
                prebuilt_data_dir: std::ptr::null(),
                staging_dir: std::ptr::null(),
            };

            f_setup(&mut traits);
            f_init(&mut traits);
            // 部署 schema（首次把 luna_pinyin yaml 编译成二进制词典到 user_data_dir/build；
            // 之后缓存命中很快）。Join 等部署完再用，保证候选可用。
            let _ = f_maint(1 /* full_check */);
            f_join();
            // CString 必须活到 Setup/Initialize 调用结束——上面已同步调用完，可安全释放。

            let session = f_create();
            if session == 0 {
                return None;
            }
            // 选简体全拼 schema（不存在则用繁体全拼兜底）。
            let simp = CString::new("luna_pinyin_simp").ok()?;
            if f_select(session, simp.as_ptr()) == 0 {
                if let Ok(luna) = CString::new("luna_pinyin") {
                    let _ = f_select(session, luna.as_ptr());
                }
            }

            Some(RimeEngine {
                enabled: true,
                session,
                f_process,
                f_getctx,
                f_freectx,
                f_getcommit,
                f_freecommit,
                f_clear,
                _lib: lib,
            })
        }
    }

    /// 是否中文态。
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// 中英切换（关时清在途组合）。
    pub fn toggle_enabled(&mut self) {
        self.enabled = !self.enabled;
        if !self.enabled {
            self.clear();
        }
    }

    /// 喂一个键（X11 keysym + 修饰键 mask）。返回 rime 是否「吃掉」了该键
    /// （true = 已被输入法处理·调用方不要再当普通键；false = rime 未处理·调用方按普通键走）。
    /// mask 必须带真实修饰位（见 `RIME_*_MASK`）——引擎据此放行 Ctrl 组合（快捷键）。
    pub fn process_key(&mut self, keysym: i32, mask: i32) -> bool {
        if !self.enabled {
            return false;
        }
        // SAFETY: session 有效·FFI 调用。
        unsafe { (self.f_process)(self.session, keysym as c_int, mask as c_int) != 0 }
    }

    /// 取上屏文本（有已确定的提交则返回·并清提交缓冲）。每次 process_key 后调一次。
    pub fn take_commit(&mut self) -> Option<String> {
        // SAFETY: RIME_STRUCT 初始化 data_size 后调 GetCommit；用完 FreeCommit。
        unsafe {
            let mut commit = RimeCommit {
                data_size: struct_init_size::<RimeCommit>(),
                text: std::ptr::null_mut(),
            };
            let out = if (self.f_getcommit)(self.session, &mut commit) != 0 && !commit.text.is_null()
            {
                let s = CStr::from_ptr(commit.text).to_string_lossy().into_owned();
                if s.is_empty() {
                    None
                } else {
                    Some(s)
                }
            } else {
                None
            };
            (self.f_freecommit)(&mut commit);
            out
        }
    }

    /// 读当前上下文（在途拼音 preedit + 当前页候选 + 高亮项）。
    /// 返回 (preedit, candidates, highlighted_in_page)。
    fn context(&self) -> (String, Vec<String>, usize) {
        // SAFETY: RIME_STRUCT 初始化后 GetContext；用完 FreeContext。
        unsafe {
            let mut ctx = std::mem::zeroed::<RimeContext>();
            ctx.data_size = struct_init_size::<RimeContext>();
            if (self.f_getctx)(self.session, &mut ctx) == 0 {
                return (String::new(), Vec::new(), 0);
            }
            let preedit = if ctx.composition.preedit.is_null() {
                String::new()
            } else {
                CStr::from_ptr(ctx.composition.preedit)
                    .to_string_lossy()
                    .into_owned()
            };
            let mut cands = Vec::new();
            let n = ctx.menu.num_candidates.max(0) as usize;
            if !ctx.menu.candidates.is_null() {
                for i in 0..n {
                    let c = &*ctx.menu.candidates.add(i);
                    if c.text.is_null() {
                        continue;
                    }
                    cands.push(CStr::from_ptr(c.text).to_string_lossy().into_owned());
                }
            }
            let hi = ctx.menu.highlighted_candidate_index.max(0) as usize;
            (self.f_freectx)(&mut ctx);
            (preedit, cands, hi)
        }
    }

    /// 在途拼音串（候选框顶部展示）。
    pub fn preedit(&self) -> String {
        self.context().0
    }

    /// 当前页候选词。
    pub fn candidates(&self) -> Vec<String> {
        self.context().1
    }

    /// 当前页高亮候选下标。
    pub fn highlighted(&self) -> usize {
        self.context().2
    }

    /// 是否正在组合（有在途拼音或候选）。
    pub fn is_composing(&self) -> bool {
        let (p, c, _) = self.context();
        !p.is_empty() || !c.is_empty()
    }

    /// 渲染候选框用：组合中返回 (preedit, 当前页候选, 高亮下标)，否则 None（一次读上下文）。
    pub fn overlay(&self) -> Option<(String, Vec<String>, usize)> {
        let (p, c, h) = self.context();
        if p.is_empty() && c.is_empty() {
            None
        } else {
            Some((p, c, h))
        }
    }

    /// 清空在途组合。
    pub fn clear(&self) {
        // SAFETY: FFI。
        unsafe { (self.f_clear)(self.session) }
    }
}

impl Drop for RimeEngine {
    fn drop(&mut self) {
        // 销毁会话（库句柄 _lib 随后析构）。DestroySession 非必需符号·尽力而为。
        // SAFETY: session 仅此处销毁。
        unsafe {
            if let Ok(f) = self._lib.get::<FnDestroySession>(b"RimeDestroySession\0") {
                let _ = f(self.session);
            }
        }
    }
}
