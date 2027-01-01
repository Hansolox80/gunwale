//! What Windows does differently for the package of the Microsoft Store (MSIX). The names that the
//! package declares are in `packaging/windows/AppxManifest.xml`.

use std::path::PathBuf;

use windows::ApplicationModel::{StartupTask, StartupTaskState};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Storage::Packaging::Appx::{
    APPLICATION_USER_MODEL_ID_MAX_LENGTH, GetCurrentApplicationUserModelId, GetCurrentPackageFamilyName,
    PACKAGE_FAMILY_NAME_MAX_LENGTH,
};
use windows::core::{HSTRING, PWSTR};

/// `TaskId` in the manifest.
const STARTUP_TASK: &str = "StartWithWindows";

/// The folder that Windows keeps for the data of this package, and removes with it. `None` when the
/// program runs outside its package.
pub fn local_state() -> Option<PathBuf> {
    let mut name = [0u16; PACKAGE_FAMILY_NAME_MAX_LENGTH as usize + 1];
    let mut length = name.len() as u32;
    // SAFETY: the buffer is as long as `length` says; the answer counts the zero at its end.
    let answer = unsafe { GetCurrentPackageFamilyName(&mut length, Some(PWSTR(name.as_mut_ptr()))) };
    if answer != ERROR_SUCCESS {
        return None;
    }
    let family = String::from_utf16(name.get(..(length as usize).checked_sub(1)?)?).ok()?;
    let local = directories::BaseDirs::new()?.data_local_dir().to_path_buf();
    Some(local.join("Packages").join(family).join("LocalState"))
}

/// The name that Windows knows this program of the package by.
pub fn app_id() -> Option<String> {
    let mut name = [0u16; APPLICATION_USER_MODEL_ID_MAX_LENGTH as usize + 1];
    let mut length = name.len() as u32;
    // SAFETY: the buffer is as long as `length` says; the answer counts the zero at its end.
    let answer = unsafe { GetCurrentApplicationUserModelId(&mut length, Some(PWSTR(name.as_mut_ptr()))) };
    if answer != ERROR_SUCCESS {
        return None;
    }
    String::from_utf16(name.get(..(length as usize).checked_sub(1)?)?).ok()
}

fn startup_task() -> windows::core::Result<StartupTask> {
    StartupTask::GetAsync(&HSTRING::from(STARTUP_TASK))?.join()
}

fn startup_state() -> Option<StartupTaskState> {
    startup_task()
        .and_then(|task| task.State())
        .inspect_err(|e| tracing::warn!("could not read the startup task: {e}"))
        .ok()
}

fn is_on(state: StartupTaskState) -> bool {
    matches!(state, StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy)
}

pub fn is_autostart_enabled() -> bool {
    startup_state().is_some_and(is_on)
}

/// Turned off in the Task Manager or by the organisation: the program can't turn it on again.
pub fn is_autostart_blocked_by_os() -> bool {
    matches!(startup_state(), Some(StartupTaskState::DisabledByUser | StartupTaskState::DisabledByPolicy))
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let change = || {
        let task = startup_task()?;
        if enabled { task.RequestEnableAsync()?.join() } else { task.Disable().and_then(|()| task.State()) }
    };
    let state = change().map_err(|e| format!("could not change the startup task: {e}"))?;
    if is_on(state) == enabled { Ok(()) } else { Err(format!("Windows left the startup task in state {}", state.0)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_a_package_the_usual_folders_are_used() {
        assert_eq!(local_state(), None);
        assert_eq!(app_id(), None);
    }

    #[test]
    fn the_startup_task_is_the_one_of_the_manifest() {
        let manifest = include_str!("../../packaging/windows/AppxManifest.xml");
        assert!(manifest.contains(&format!("TaskId=\"{STARTUP_TASK}\"")));
    }
}
