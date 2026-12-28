//! Core library of the browser. The binary (`main.rs`) only wires the event
//! loop; every module here is usable (and tested) on its own.
//!
//! Product identity constants live in [`branding`].

pub mod adblock;
pub mod app;
pub mod assets;
pub mod autocomplete;
pub mod autofill;
pub mod branding;
pub mod config;
pub mod customization;
pub mod downloader;
pub mod dialogs;
pub mod downloads;
pub mod drag_look;
pub mod drawer;
pub mod energy;
pub mod favicons;
pub mod filter_lists;
pub mod fullscreen;
pub mod i18n;
pub mod import_preview;
pub mod ipc;
pub mod keys;
pub mod launch;
pub mod link_preview;
pub mod loads;
pub mod memory;
pub mod migration;
pub mod navigation;
pub mod outside;
pub mod owner_only;
pub mod page_scripts;
pub mod pictures;
pub mod platform;
pub mod preload;
pub mod privacy;
pub mod private_mode;
pub mod protocol;
mod public_suffix;
pub mod release_notes;
pub mod startup;
pub mod stats;
pub mod storage;
pub mod tabs;
pub mod timemachine;
pub mod uninstaller;
pub mod update_install;
pub mod updater;
pub mod userscripts;
pub mod vault;
pub mod video_ads;
pub mod wallpaper;
pub mod webapps;
pub mod webview;
pub mod workspaces;
pub mod zoom;
