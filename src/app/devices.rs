use super::{Browser, Capability, TabId, UserEvent};
use crate::device_sync;
use serde_json::json;
use std::path::PathBuf;

impl Browser {
    pub(super) fn sync_action(&mut self, tab: TabId, cap: Capability, action: &str, code: String) {
        let active = device_sync::file(&self.paths).is_file();
        let reply = Some((tab, cap));
        let ok = match action {
            "status" => true,
            "pair" if !active && code.len() == 43 => {
                if let Some(path) = self.views.pick_folder(None) {
                    return self.start_sync(reply, Some((path, code)));
                }
                false
            }
            "now" if active => return self.start_sync(reply, None),
            "stop" if active => {
                let stopped = device_sync::disconnect(&self.paths);
                if stopped {
                    self.next_sync = None;
                }
                stopped
            }
            _ => false,
        };
        self.send_to_page(
            tab,
            cap,
            &json!({"type":"syncResult","ok":ok,"active":device_sync::file(&self.paths).is_file()}),
        );
    }

    pub(super) fn start_sync(&mut self, reply: Option<(TabId, Capability)>, pair: Option<(PathBuf, String)>) {
        let (window, proxy, paths) = (self.views.window_id(), self.proxy.clone(), self.paths.clone());
        std::thread::spawn(move || {
            let result = device_sync::run(&paths, pair);
            let value = json!({"type":"syncResult","ok":result.is_ok(),"added":result.ok(),"active":device_sync::file(&paths).is_file()});
            let _ = proxy.send_event(UserEvent::DeviceResult { window, reply, value });
        });
    }

    #[cfg(windows)]
    pub(super) fn extension_action(&self, tab: TabId, cap: Capability, action: String, id: String) {
        let flag = device_sync::extensions(&self.paths);
        let runtime = device_sync::extension_runtime(&self.paths);
        let ok = match action.as_str() {
            "on" => crate::config::write_atomic(&flag, b"enabled").is_ok(),
            "off" => !flag.exists() || std::fs::remove_file(&flag).is_ok(),
            "status" => true,
            "list" | "add" | "enable" | "disable" | "remove" if runtime && flag.is_file() => {
                let folder = if action == "add" {
                    let Some(folder) = self.views.pick_folder(None) else { return };
                    Some(folder)
                } else {
                    None
                };
                let (window, proxy) = (self.views.window_id(), self.proxy.clone());
                let callback = std::rc::Rc::new(move |mut value: serde_json::Value| {
                    value["type"] = json!("extensionReply");
                    let _ = proxy.send_event(UserEvent::DeviceResult { window, reply: Some((tab, cap)), value });
                });
                if crate::platform::extensions::manage(self.views.chrome(), action, id, folder, callback).is_ok() {
                    return;
                }
                false
            }
            _ => false,
        };
        self.send_to_page(
            tab,
            cap,
            &json!({"type":"extensionStatus","ok":ok,"runtime":runtime,"enabled":flag.is_file()}),
        );
    }
}
