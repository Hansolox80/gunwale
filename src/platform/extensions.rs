//! WebView2 owns the installed extensions and their enabled state.
use serde_json::{Value, json};
use std::{path::PathBuf, rc::Rc};
use webview2_com::{
    BrowserExtensionEnableCompletedHandler, BrowserExtensionRemoveCompletedHandler, Microsoft::Web::WebView2::Win32::*,
    ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler, take_pwstr,
};
use windows::core::{BOOL, HSTRING, Interface, PWSTR, Result};
use wry::{WebView, WebViewExtWindows};

type Reply = Rc<dyn Fn(Value)>;
pub fn manage(view: &WebView, action: String, id: String, folder: Option<PathBuf>, reply: Reply) -> Result<()> {
    // SAFETY: WebView2 and its profile are used only on the creating UI thread.
    unsafe {
        let profile = view.webview().cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile7>()?;
        if let Some(path) = folder {
            let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |status, ext| {
                reply(json!({"ok":status.is_ok() && ext.is_some()}));
                Ok(())
            }));
            return profile.AddBrowserExtension(&HSTRING::from(path.as_path()), &handler);
        }
        let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |status, list| {
            if status.is_err() || list.is_none_or(|list| inspect(&list, &action, &id, reply.clone()).is_err()) {
                reply(json!({"ok":false}));
            }
            Ok(())
        }));
        profile.GetBrowserExtensions(&handler)
    }
}

fn inspect(list: &ICoreWebView2BrowserExtensionList, action: &str, target: &str, reply: Reply) -> Result<()> {
    let mut items = Vec::new();
    // SAFETY: callbacks execute on the WebView2 UI thread. COM allocates the strings.
    unsafe {
        let mut count = 0;
        list.Count(&mut count)?;
        for i in 0..count {
            let ext = list.GetValueAtIndex(i)?;
            let mut raw = PWSTR::null();
            ext.Id(&mut raw)?;
            let id = take_pwstr(raw);
            ext.Name(&mut raw)?;
            let name = take_pwstr(raw);
            // This component is supplied by the Windows runtime itself.
            if name == "Microsoft Clipboard Extension" {
                continue;
            }
            if action == "list" {
                let mut enabled = BOOL::default();
                ext.IsEnabled(&mut enabled)?;
                items.push(json!({"name":name,"id":id,"enabled":enabled.as_bool()}));
            } else if id == target {
                if action == "remove" {
                    let done = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |status| {
                        reply(json!({"ok":status.is_ok()}));
                        Ok(())
                    }));
                    return ext.Remove(&done);
                }
                if matches!(action, "enable" | "disable") {
                    let done = BrowserExtensionEnableCompletedHandler::create(Box::new(move |status| {
                        reply(json!({"ok":status.is_ok()}));
                        Ok(())
                    }));
                    return ext.Enable(action == "enable", &done);
                }
            }
        }
    }
    reply(json!({"ok":action=="list","items":items}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tao::{event_loop::EventLoopBuilder, platform::windows::EventLoopBuilderExtWindows, window::WindowBuilder};
    use wry::{WebContext, WebViewBuilder, WebViewBuilderExtWindows};

    #[test]
    #[ignore = "requires an interactive Windows desktop and WebView2"]
    fn native_extension_lifecycle() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("fixture");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("manifest.json"), r#"{"manifest_version":3,"name":"Gunwale test","version":"1.0"}"#)
            .unwrap();
        let events = EventLoopBuilder::<()>::new().with_any_thread(true).build();
        let window = WindowBuilder::new().with_visible(false).build(&events).unwrap();
        let mut context = WebContext::new(Some(root.path().join("web-data")));
        let view = WebViewBuilder::new_with_web_context(&mut context)
            .with_browser_extensions_enabled(true)
            .build(&window)
            .unwrap();
        let call = |action: &str, id: &str| {
            let (tx, rx) = std::sync::mpsc::channel();
            manage(
                &view,
                action.into(),
                id.into(),
                (action == "add").then(|| folder.clone()),
                Rc::new(move |value| tx.send(value).unwrap()),
            )
            .unwrap();
            let value = webview2_com::wait_with_pump(rx).unwrap();
            assert_eq!(value["ok"], true, "{action}");
            value
        };
        call("add", "");
        let installed = call("list", "");
        let items = installed["items"].as_array().unwrap();
        assert!(!items.iter().any(|e| e["name"] == "Microsoft Clipboard Extension"));
        let item = items.iter().find(|e| e["name"] == "Gunwale test").unwrap();
        let id = item["id"].as_str().unwrap();
        let enabled = || {
            call("list", "")["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["id"] == id)
                .and_then(|e| e["enabled"].as_bool())
        };
        call("disable", id);
        assert_eq!(enabled(), Some(false));
        call("enable", id);
        assert_eq!(enabled(), Some(true));
        call("remove", id);
        assert_eq!(enabled(), None);
    }
}
