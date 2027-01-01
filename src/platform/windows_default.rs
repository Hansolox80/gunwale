//! The default browser of Windows. Only the person can choose it, in the settings of the system: this
//! reads the choice, and opens the place where it is made.

use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Registry::HKEY_CLASSES_ROOT;
use windows::Win32::UI::Shell::{
    AL_EFFECTIVE, ASSOCIATIONTYPE, AT_FILEEXTENSION, AT_URLPROTOCOL, ApplicationAssociationRegistration,
    IApplicationAssociationRegistration, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HRESULT, HSTRING, w};

use crate::branding;
use crate::default_browser::{Standing, Way, program_of};
use crate::uninstaller::{installed_for_everyone, read_registry_string, same_path};

#[cfg(feature = "store")]
use super::package::app_id;

/// Only a package has one.
#[cfg(not(feature = "store"))]
fn app_id() -> Option<String> {
    None
}

/// Whether `kind` opens with this very copy.
fn opens_here(all: &IApplicationAssociationRegistration, kind: &HSTRING, of: ASSOCIATIONTYPE) -> Option<bool> {
    // SAFETY: a live object, on the thread that made it. The text that comes back is ours to free.
    let chosen = unsafe {
        match all.QueryCurrentDefault(kind, of, AL_EFFECTIVE) {
            Ok(text) => {
                let name = text.to_string();
                CoTaskMemFree(Some(text.0.cast()));
                name.ok()?
            }
            Err(e) if e.code() == HRESULT::from(ERROR_FILE_NOT_FOUND) => return Some(false),
            // 0x80070483: no program is associated.
            Err(e) if e.code() == HRESULT(0x8007_0483_u32 as i32) => return Some(false),
            Err(e) => {
                tracing::warn!("Windows does not say what opens {kind}: {e}");
                return None;
            }
        }
    };
    if branding::FROM_STORE {
        let id = read_registry_string(HKEY_CLASSES_ROOT, &format!(r"{chosen}\Application"), "AppUserModelID");
        return Some(id.is_some() && id == app_id());
    }
    let command = read_registry_string(HKEY_CLASSES_ROOT, &format!(r"{chosen}\shell\open\command"), "");
    let program = std::env::current_exe().ok()?;
    Some(command.as_deref().and_then(program_of).is_some_and(|named| same_path(Path::new(named), &program)))
}

/// Where the settings of Windows show this copy, if it is in their list.
fn place_in_settings() -> Option<String> {
    if branding::FROM_STORE {
        return Some(app_id().map_or_else(String::new, |id| format!("?registeredAUMID={}", id.replace('!', "%21"))));
    }
    let program = std::env::current_exe().ok()?;
    let whose = if installed_for_everyone(program.parent()?)? { "registeredAppMachine" } else { "registeredAppUser" };
    Some(format!("?{whose}={}", branding::APP_NAME))
}

pub fn default_browser(done: impl FnOnce(Standing) + Send + 'static) {
    // SAFETY: COM runs on the thread of the window; plain creation of an object of the system.
    let all: windows::core::Result<IApplicationAssociationRegistration> =
        unsafe { CoCreateInstance(&ApplicationAssociationRegistration, None, CLSCTX_INPROC_SERVER) };
    let all = all.inspect_err(|e| tracing::warn!("Windows does not say what the default browser is: {e}")).ok();
    let asked = |kind: &str, of| opens_here(all.as_ref()?, &HSTRING::from(kind), of);
    let links = asked("http", AT_URLPROTOCOL).zip(asked("https", AT_URLPROTOCOL)).map(|(plain, secure)| plain && secure);
    let way = if place_in_settings().is_some() { Way::Settings } else { Way::Installed };
    done(Standing { links, files: asked(".html", AT_FILEEXTENSION), way });
}

/// Opens the settings of Windows. Windows 11 goes straight to this program
/// (<https://learn.microsoft.com/windows/apps/develop/launch/launch-default-apps-settings>), an older one
/// shows the whole list.
pub fn make_default_browser(done: impl FnOnce(bool) + Send + 'static) {
    let target = format!("ms-settings:defaultapps{}", place_in_settings().unwrap_or_default());
    // SAFETY: valid UTF-16 strings that live through the call.
    let opened = unsafe { ShellExecuteW(None::<HWND>, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL) };
    // By its definition: up to 32 is an error.
    done(opened.0 as usize > 32);
}
