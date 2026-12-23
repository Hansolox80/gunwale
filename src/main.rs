//! Entry point: logging, preferences, the storage thread, multi-window
//! `tao` event loop (normal + isolated Private Browsing windows) and
//! zero-idle-CPU wakeup scheduling.

// No console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use gunwale::app::{Browser, UserEvent};
use gunwale::config::{self, Paths, Session};
use gunwale::favicons::{self, Fetcher};
use gunwale::private_mode;
use gunwale::storage::{self, StorageHandle};
use gunwale::{branding, platform};
use tao::event::{ElementState, Event, MouseButton, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::WindowId;

fn init_logging() {
    use tracing_subscriber::filter::{LevelFilter, Targets};
    use tracing_subscriber::prelude::*;
    // `RUST_LOG=debug`, or per module: `RUST_LOG=info,gunwale::storage=debug`.
    let filter = std::env::var("RUST_LOG")
        .ok()
        .and_then(|spec| spec.parse::<Targets>().ok())
        .unwrap_or_else(|| Targets::new().with_default(LevelFilter::INFO));
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_target(false).with_filter(filter))
        .init();
}

/// Forward native menu clicks into the event loop.
fn install_menu_handler(proxy: EventLoopProxy<UserEvent>) {
    let proxy = Mutex::new(proxy);
    muda::MenuEvent::set_event_handler(Some(Arc::new(move |event: muda::MenuEvent| {
        if let Ok(proxy) = proxy.lock() {
            let _ = proxy.send_event(UserEvent::Menu(event.id.0));
        }
    })));
}

fn main() {
    // Read the hardware acceleration preference before anything else so the
    // platform layer can adjust the process environment while still single-threaded.
    let Some(paths) = Paths::resolve() else {
        eprintln!("{}: could not determine the user configuration directory", branding::APP_NAME);
        std::process::exit(1);
    };
    let config = config::load_config(&paths.config_file());
    platform::prepare_environment(config.performance.hardware_acceleration);

    init_logging();
    tracing::info!("{} {} starting", branding::APP_NAME, branding::APP_VERSION);

    let launch_args: Vec<String> = std::env::args().skip(1).collect();
    let launch_private = launch_args.iter().any(|a| a == "--private");
    if launch_args.iter().any(|a| a == "--autostart") {
        tracing::info!("launched via OS autostart (--autostart)");
    }

    let session: Session = if !launch_private && config.performance.restore_tabs {
        config::load_json_or_default(&paths.session_file())
    } else {
        Session::default()
    };

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    install_menu_handler(event_loop.create_proxy());

    // Storage thread (SQLite + atomic file writes). The favicon downloader is
    // only started the first time an icon actually needs fetching.
    let favicon_cache = favicons::shared_cache();
    let storage_handle: Arc<OnceLock<StorageHandle>> = Arc::new(OnceLock::new());
    let fetcher: Mutex<Option<Fetcher>> = Mutex::new(None);
    let sink_proxy = event_loop.create_proxy();
    let fetch_handle = Arc::clone(&storage_handle);
    let mut storage_thread = if launch_private {
        None
    } else {
        let st = storage::spawn(
            paths.storage_file(),
            favicon_cache.clone(),
            move |event| {
                let _ = sink_proxy.send_event(UserEvent::Storage(event));
            },
            move |origin, url| {
                let Ok(mut slot) = fetcher.lock() else { return };
                if slot.is_none() {
                    let Some(handle) = fetch_handle.get() else { return };
                    *slot = Some(favicons::spawn_fetcher(handle.clone()));
                }
                if let Some(f) = slot.as_ref() {
                    f.fetch(origin, url);
                }
            },
        );
        let _ = storage_handle.set(st.handle.clone());
        Some(st)
    };

    let first_window = if launch_private {
        Browser::new_private(&event_loop, event_loop.create_proxy(), paths.clone(), &config)
    } else {
        let handle = storage_thread.as_ref().map_or_else(StorageHandle::disconnected, |s| s.handle.clone());
        Browser::new(&event_loop, event_loop.create_proxy(), paths.clone(), config.clone(), session, handle, favicon_cache)
    };
    let first_window = match first_window {
        Ok(b) => b,
        Err(e) => {
            tracing::error!("{e}");
            eprintln!("{}: {e}", branding::APP_NAME);
            if let Some(mut st) = storage_thread.take() {
                st.shutdown();
            }
            std::process::exit(1);
        }
    };

    let mut windows: HashMap<WindowId, Browser> = HashMap::new();
    let mut primary_window_id: Option<WindowId> = (!launch_private).then_some(first_window.window_id());
    let mut focused_window: WindowId = first_window.window_id();
    windows.insert(first_window.window_id(), first_window);

    // Defensive cleanup of orphaned private browsing directories off the cold-start critical path.
    let _ = std::thread::Builder::new().name("private-cleanup".into()).spawn(|| {
        let cleaned = private_mode::cleanup_orphaned_profiles();
        if cleaned > 0 {
            tracing::info!("cleaned up {cleaned} orphaned private session folder(s)");
        }
    });

    let proxy = event_loop.create_proxy();
    let close_window = |windows: &mut HashMap<WindowId, Browser>,
                        primary: &mut Option<WindowId>,
                        id: WindowId| {
        if let Some(mut browser) = windows.remove(&id) {
            browser.shutdown();
            let private_profile = browser.take_private_profile();
            // Drop all web views & WebContext BEFORE removing the ephemeral directory.
            drop(browser);
            if let Some(profile) = private_profile {
                profile.cleanup_async();
            }
            if *primary == Some(id) {
                *primary = None;
            }
        }
    };

    event_loop.run(move |event, target, control_flow| {
        match event {
            Event::WindowEvent { window_id, event, .. } => match event {
                WindowEvent::CloseRequested => {
                    close_window(&mut windows, &mut primary_window_id, window_id);
                }
                WindowEvent::Focused(true) => {
                    focused_window = window_id;
                    if let Some(b) = windows.get_mut(&window_id) {
                        b.on_window_focused();
                    }
                }
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                    if let Some(b) = windows.get_mut(&window_id) {
                        b.relayout();
                    }
                }
                WindowEvent::CursorMoved { .. } => {
                    if let Some(b) = windows.get_mut(&window_id) {
                        b.on_pointer_moved();
                    }
                }
                WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                    if let Some(b) = windows.get_mut(&window_id) {
                        b.on_primary_button(state == ElementState::Pressed);
                    }
                }
                _ => {}
            },
            Event::UserEvent(user_event) => match user_event {
                UserEvent::OpenPrivateWindow => {
                    let base_cfg = primary_window_id
                        .and_then(|id| windows.get(&id))
                        .or_else(|| windows.get(&focused_window))
                        .map(|b| b.config().clone())
                        .unwrap_or_else(|| config.clone());
                    match Browser::new_private(target, proxy.clone(), paths.clone(), &base_cfg) {
                        Ok(priv_win) => {
                            let id = priv_win.window_id();
                            focused_window = id;
                            windows.insert(id, priv_win);
                        }
                        Err(e) => tracing::error!("could not open private window: {e}"),
                    }
                }
                UserEvent::Storage(ev) => {
                    if let Some(id) = primary_window_id
                        && let Some(b) = windows.get_mut(&id)
                    {
                        b.handle_user_event(UserEvent::Storage(ev));
                    }
                }
                UserEvent::Menu(menu_id) => {
                    if let Some(b) = windows.get_mut(&focused_window) {
                        b.handle_user_event(UserEvent::Menu(menu_id));
                    }
                }
                other => {
                    if let Some(win_id) = event_window_id(&other)
                        && let Some(b) = windows.get_mut(&win_id)
                    {
                        b.handle_user_event(other);
                    }
                }
            },
            Event::MainEventsCleared => {
                for b in windows.values_mut() {
                    b.flush();
                }
            }
            _ => {}
        }

        let exiting: Vec<WindowId> =
            windows.iter().filter(|(_, b)| b.exit_requested()).map(|(&id, _)| id).collect();
        for id in exiting {
            close_window(&mut windows, &mut primary_window_id, id);
        }

        if windows.is_empty() {
            if let Some(mut st) = storage_thread.take() {
                st.shutdown();
            }
            private_mode::finish_cleanup();
            *control_flow = ControlFlow::Exit;
            return;
        }

        let now = Instant::now();
        let next_wake = windows.values_mut().filter_map(|b| b.tick(now)).min();
        *control_flow = match next_wake {
            Some(when) => ControlFlow::WaitUntil(when),
            None => ControlFlow::Wait,
        };
    });
}

fn event_window_id(event: &UserEvent) -> Option<WindowId> {
    match event {
        UserEvent::Ipc { window, .. }
        | UserEvent::TitleChanged { window, .. }
        | UserEvent::PageLoad { window, .. }
        | UserEvent::NewWindowRequested { window, .. }
        | UserEvent::CrossNavigate { window, .. }
        | UserEvent::Tab { window, .. }
        | UserEvent::Script { window, .. }
        | UserEvent::Download { window, .. }
        | UserEvent::DataCleared { window, .. }
        | UserEvent::UpdateChecked { window, .. }
        | UserEvent::MigrationLoaded { window, .. }
        | UserEvent::MigrationProgress { window, .. }
        | UserEvent::MigrationPreview { window, .. }
        | UserEvent::AdblockUpdated { window, .. }
        | UserEvent::DiagnosticsReady { window, .. }
        | UserEvent::DeferredNavigationAbort { window, .. }
        | UserEvent::WindowSignal { window, .. } => Some(*window),
        UserEvent::Storage(_) | UserEvent::Menu(_) | UserEvent::OpenPrivateWindow => None,
    }
}
