//! Entry point: logging, preferences, the storage thread, the `tao` event
//! loop and orchestration.

// No console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use mbrowser::app::{Browser, UserEvent};
use mbrowser::config::{self, Paths, Session};
use mbrowser::favicons::{self, Fetcher};
use mbrowser::storage::{self, StorageHandle};
use mbrowser::{branding, platform};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};

fn init_logging() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).init();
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

    let session: Session = if config.performance.restore_tabs {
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
    let mut storage_thread = storage::spawn(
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
    let _ = storage_handle.set(storage_thread.handle.clone());

    let browser = Browser::new(
        &event_loop,
        event_loop.create_proxy(),
        paths,
        config,
        session,
        storage_thread.handle.clone(),
        favicon_cache,
    );
    let mut browser = match browser {
        Ok(b) => b,
        Err(e) => {
            tracing::error!("{e}");
            eprintln!("{}: {e}", branding::APP_NAME);
            storage_thread.shutdown();
            std::process::exit(1);
        }
    };

    let mut finish = move |browser: &mut Browser| {
        browser.shutdown();
        // Flushes the session/config writes queued by `shutdown`.
        storage_thread.shutdown();
    };

    event_loop.run(move |event, _target, control_flow| {
        match event {
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => {
                    finish(&mut browser);
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => browser.relayout(),
                _ => {}
            },
            Event::UserEvent(user_event) => browser.handle_user_event(user_event),
            Event::MainEventsCleared => browser.flush(),
            _ => {}
        }

        if browser.exit_requested() {
            finish(&mut browser);
            *control_flow = ControlFlow::Exit;
            return;
        }
        *control_flow = ControlFlow::WaitUntil(browser.tick(Instant::now()));
    });
}
