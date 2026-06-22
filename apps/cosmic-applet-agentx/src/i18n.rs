// ─── AgentX applet i18n（Fluent · 标准 cosmic-applets 模式）──────────────────
//
// `fl!("key")` 宏从 LANGUAGE_LOADER 读取当前语言字符串。
// 启动时 init() 按系统 locale 选语言；运行时 set_language() 切换（中英），
// 切后下一次 view() 即用新语言渲染。

use i18n_embed::{
    fluent::{fluent_language_loader, FluentLanguageLoader},
    unic_langid::LanguageIdentifier,
    LanguageLoader,
};
use rust_embed::RustEmbed;
use std::sync::LazyLock;

#[derive(RustEmbed)]
#[folder = "i18n/"]
struct Localizations;

pub static LANGUAGE_LOADER: LazyLock<FluentLanguageLoader> = LazyLock::new(|| {
    let loader = fluent_language_loader!();
    loader
        .load_fallback_language(&Localizations)
        .expect("加载 fallback 语言失败");
    loader
});

/// 启动按系统 locale 选语言（拿不到则留 fallback=en）。
pub fn init() {
    let requested = i18n_embed::DesktopLanguageRequester::requested_languages();
    let _ = i18n_embed::select(&*LANGUAGE_LOADER, &Localizations, &requested);
}

/// 运行时切语言（"zh-CN" / "en"）。切后 view() 重渲即生效。
pub fn set_language(lang: &str) {
    if let Ok(li) = lang.parse::<LanguageIdentifier>() {
        let _ = LANGUAGE_LOADER.load_languages(&Localizations, &[li]);
    }
}

/// 当前激活语言的 ISO 码（"zh" / "en"…），用于 UI 显示切换按钮。
pub fn current_language() -> String {
    LANGUAGE_LOADER.current_language().language.to_string()
}

#[macro_export]
macro_rules! fl {
    ($message_id:literal) => {{
        i18n_embed_fl::fl!($crate::i18n::LANGUAGE_LOADER, $message_id)
    }};
    ($message_id:literal, $($args:expr),*) => {{
        i18n_embed_fl::fl!($crate::i18n::LANGUAGE_LOADER, $message_id, $($args), *)
    }};
}
