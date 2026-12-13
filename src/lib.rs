//! MagicInput VN — dùng chung một bàn phím, chuột và clipboard cho hai máy tính qua mạng LAN.
//!
//! Tác giả: Hiệp Phạm.

pub mod clipboard;
pub mod config;
pub mod crypto;
pub mod discovery;
pub mod engine;
pub mod gui;
pub mod i18n;
pub mod input;
pub mod keymap;
pub mod layout;
pub mod net;
pub mod protocol;

pub const APP_NAME: &str = "MagicInput VN";
pub const APP_ID: &str = "magicinput-vn";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_TCP_PORT: u16 = 47820;
pub const DEFAULT_DISCOVERY_PORT: u16 = 47821;
