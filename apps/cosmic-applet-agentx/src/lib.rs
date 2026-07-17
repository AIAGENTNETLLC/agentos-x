// ─── cosmic-applet-agentx 共享库 ─────────────────────────────────────────────
//
// 把对话核心（数据类型 + daemon IPC + SSE）与 i18n 抽到 lib，供两个 binary 共享：
//   · src/main.rs    — cosmic-applet-agentx：panel 顶栏 applet，点击弹 popup
//   · src/sidebar.rs — cosmic-agentx-sidebar：layer-shell 右侧常驻对话栏
// `fl!` 宏定义在 i18n 里（#[macro_export]），两 bin 经 `use cosmic_applet_agentx::fl;`
// 复用同一份 Fluent 资源。

pub mod chat_core;
pub mod deep_link;
pub mod i18n;
pub mod launchers;
