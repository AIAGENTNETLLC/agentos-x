//! 每页一文件（根治 main.rs 巨石）。M2 迁 6 页，M3 迁余 7 页，13 页全数落位。
//!
//! 约定：`impl SettingsApp` 跨模块拆分（同 crate，字段根私有即可达）；
//! 页面方法一律 `pub(crate)`，仅供根 update() 分发。

pub mod appearance;
pub mod bluetooth;
pub mod datetime;
pub mod display;
pub mod input_method;
pub mod keyboard_mouse;
pub mod network;
pub mod overview;
pub mod power;
pub mod region;
pub mod sound;
pub mod system_update;
pub mod users;
