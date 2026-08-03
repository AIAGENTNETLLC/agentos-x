//! M2：每页一文件（根治 main.rs 巨石）。M3 页仍留 main.rs，下批迁入。
//!
//! 约定：`impl SettingsApp` 跨模块拆分（同 crate，字段根私有即可达）；
//! 页面方法一律 `pub(crate)`，仅供根 update() 分发。

pub mod bluetooth;
pub mod display;
pub mod network;
pub mod overview;
pub mod sound;
pub mod system_update;
