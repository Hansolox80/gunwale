//! Core library of the browser. The binary (`main.rs`) only wires the event
//! loop; every module here is usable (and tested) on its own.
//!
//! The product name is provisional: see [`branding`].

pub mod adblock;
pub mod app;
pub mod autofill;
pub mod branding;
pub mod config;
pub mod downloads;
pub mod energy;
pub mod favicons;
pub mod i18n;
pub mod ipc;
pub mod memory;
pub mod migration;
pub mod navigation;
pub mod page_scripts;
pub mod platform;
pub mod preload;
pub mod privacy;
pub mod private_mode;
pub mod protocol;
pub mod startup;
pub mod storage;
pub mod tabs;
pub mod updater;
pub mod userscripts;
pub mod vault;
pub mod webview;
pub mod zoom;
