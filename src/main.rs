//! Entry point: logging, preferences, the storage thread, multi-window
//! `tao` event loop (normal + isolated Private Browsing windows) and
//! zero-idle-CPU wakeup scheduling.

// No console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use gunwale::app::{Browser, Drags, DropPlace, MoveTo, Moves, Point, UserEvent, window_of};
use gunwale::config::{self, Config, Paths, Session};
use gunwale::favicons::{self, Fetcher, SharedFavicons};
use gunwale::launch::{self, Launch, LaunchRequest};
use gunwale::navigation;
use gunwale::owner_only;
use gunwale::private_mode::{self, Ending};
use gunwale::storage::{self, StorageHandle, StorageThread};
use gunwale::tabs::TabId;
use gunwale::timemachine::library::Handle as TimeMachine;
use gunwale::update_install::{self, Helper};
use gunwale::platform::{self, MenuChoice, WindowEventSignal};
use gunwale::{autofill, branding, i18n, keys};
use tao::event::{ElementState, Event, MouseButton, WindowEvent};
use gunwale::webapps::{WebApp, WebApps};
use gunwale::webview::ViewError;
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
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

/// The menu bar of macOS, which tells the event loop what the person chose.
fn show_menu_bar(proxy: EventLoopProxy<UserEvent>, lang: &str) {
    let proxy = Mutex::new(proxy);
    platform::on_menu(move |choice| {
        if let Ok(proxy) = proxy.lock() {
            let _ = proxy.send_event(UserEvent::Menu(choice));
        }
    });
    platform::set_menu_bar(&|key| i18n::t(lang, key));
}

/// What normal windows share. The storage thread (SQLite + atomic file writes)
/// starts with the first of them: a private launch never touches the disk.
struct Profile {
    paths: Paths,
    proxy: EventLoopProxy<UserEvent>,
    favicons: SharedFavicons,
    storage: Option<StorageThread>,
    time_machine: TimeMachine,
}

impl Profile {
    fn new(paths: Paths, proxy: EventLoopProxy<UserEvent>) -> Self {
        let time_machine = TimeMachine::new(paths.time_machine_file());
        Self { paths, proxy, favicons: favicons::shared_cache(), storage: None, time_machine }
    }

    fn open_window(
        &mut self,
        target: &EventLoopWindowTarget<UserEvent>,
        config: Config,
        urls: &[String],
        beside: Option<&Browser>,
    ) -> Result<Browser, ViewError> {
        let mut session: Session = config::load_json_or_default(&self.paths.session_file());
        if !config.performance.restore_tabs && !session.restart {
            session = Session::default();
        }
        // The engine runs already when the window of a site is open.
        let only_websites_left = beside.is_some() || self.forget_own_pages(&config);
        let browser = self.window(target, config, session, urls, beside, None)?;
        if !only_websites_left {
            browser.forget_forms();
        }
        Ok(browser)
    }

    /// `beside`: a window of this profile that is open already.
    fn window(
        &mut self,
        target: &EventLoopWindowTarget<UserEvent>,
        config: Config,
        session: Session,
        urls: &[String],
        beside: Option<&Browser>,
        app: Option<WebApp>,
    ) -> Result<Browser, ViewError> {
        let storage = self
            .storage
            .get_or_insert_with(|| spawn_storage(&self.paths, self.favicons.clone(), self.proxy.clone()))
            .handle
            .clone();
        let (proxy, paths) = (self.proxy.clone(), self.paths.clone());
        let (favicons, machine) = (self.favicons.clone(), self.time_machine.clone());
        Browser::new(target, proxy, paths, config, session, urls, storage, favicons, machine, beside, app)
    }

    /// The window of the installed site `id`. `None`: there is none with this id.
    fn open_app(
        &mut self,
        target: &EventLoopWindowTarget<UserEvent>,
        config: Config,
        id: &str,
        beside: Option<&Browser>,
    ) -> Option<Result<Browser, ViewError>> {
        let app = WebApps::load(&self.paths).find(id)?.clone();
        if beside.is_none() {
            self.forget_own_pages(&config);
        }
        Some(self.window(target, config, Session::default(), &[], beside, Some(app)))
    }

    /// At the first start after an update and before the engine starts, see
    /// [`autofill::forget_own_pages`]. False when some text can be left.
    fn forget_own_pages(&self, config: &Config) -> bool {
        let settings = self.paths.config_file();
        let Some(file) = platform::TYPED_TEXT_FILE.filter(|_| config::is_from_older_version(&settings)) else {
            return true;
        };
        match autofill::forget_own_pages(&self.paths.web_data_dir.join(file)) {
            Ok(texts) => {
                tracing::info!("forgot {texts} texts of our own pages that the engine had kept");
                // Saved by this version, it is not done again.
                if let Err(e) = config::save_json(&settings, config) {
                    tracing::warn!("could not save the settings: {e}");
                }
                true
            }
            Err(e) => {
                tracing::warn!("the engine forgets the text of all forms: {e}");
                false
            }
        }
    }

    fn shutdown(&mut self) {
        self.time_machine.finish();
        if let Some(mut storage) = self.storage.take() {
            storage.shutdown();
        }
    }
}

/// The favicon downloader is only started the first time an icon actually needs fetching.
fn spawn_storage(paths: &Paths, favicons: SharedFavicons, proxy: EventLoopProxy<UserEvent>) -> StorageThread {
    let fetch_handle: Arc<OnceLock<StorageHandle>> = Arc::new(OnceLock::new());
    let storage_handle = Arc::clone(&fetch_handle);
    let fetcher: Mutex<Option<Fetcher>> = Mutex::new(None);
    let thread = storage::spawn(
        paths.storage_file(),
        favicons,
        move |event| {
            let _ = proxy.send_event(UserEvent::Storage(event));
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
    let _ = storage_handle.set(thread.handle.clone());
    thread
}

/// A window that has the engine of the profile, and what its windows share.
fn any_of_profile(windows: &HashMap<WindowId, Browser>) -> Option<&Browser> {
    windows.values().find(|b| b.is_normal()).or_else(|| windows.values().find(|b| !b.is_private()))
}

/// The window of an installed site, in front of the others. False when no site has this `id`: it was
/// removed and somebody kept the shortcut, so the browser opens.
fn open_app(
    target: &EventLoopWindowTarget<UserEvent>,
    profile: &mut Profile,
    windows: &mut HashMap<WindowId, Browser>,
    focused: &mut WindowId,
    id: &str,
    activation: Option<&str>,
) -> bool {
    if let Some(open) = window_of(&*windows, id).and_then(|id| windows.get(&id)) {
        open.raise(activation);
        return true;
    }
    let beside = any_of_profile(windows);
    let config = beside.map_or_else(|| config::load_config(&profile.paths.config_file()), |b| b.config().clone());
    match profile.open_app(target, config, id, beside) {
        Some(Ok(b)) => {
            b.raise(activation);
            *focused = b.window_id();
            windows.insert(*focused, b);
        }
        Some(Err(e)) => tracing::error!("could not open a window: {e}"),
        None => return false,
    }
    true
}

/// Links go to the open normal window. A window is only created when there is none (or for private ones).
fn open_request(
    target: &EventLoopWindowTarget<UserEvent>,
    profile: &mut Profile,
    windows: &mut HashMap<WindowId, Browser>,
    primary: &mut Option<WindowId>,
    focused: &mut WindowId,
    LaunchRequest { urls, private, app, activation }: LaunchRequest,
) {
    if let Some(id) = app.filter(|_| !private)
        && open_app(target, profile, windows, focused, &id, activation.as_deref())
    {
        return;
    }
    let saved_config = |paths: &Paths| config::load_config(&paths.config_file());
    let normal = primary.filter(|id| windows.contains_key(id));
    if !private
        && let Some(b) = normal.and_then(|id| windows.get_mut(&id))
    {
        b.open_links(&urls);
        b.raise(activation.as_deref());
        return;
    }
    let opened = if private {
        let front = windows.get(&normal.unwrap_or(*focused));
        let config = front.map_or_else(|| saved_config(&profile.paths), |b| b.config().clone());
        Browser::new_private(target, profile.proxy.clone(), profile.paths.clone(), &config, &urls)
    } else {
        let beside = any_of_profile(windows);
        let config = beside.map_or_else(|| saved_config(&profile.paths), |b| b.config().clone());
        profile.open_window(target, config, &urls, beside)
    };
    match opened {
        Ok(b) => {
            if activation.is_some() {
                b.raise(activation.as_deref());
            }
            let id = b.window_id();
            *focused = id;
            if !private {
                *primary = Some(id);
            }
            windows.insert(id, b);
        }
        Err(e) => tracing::error!("could not open a window: {e}"),
    }
}

/// The answer of a script names the tab that was asked. That one can be in another window by now, long after
/// everything that its page told before the move ([`Moves`]).
fn follow_page(windows: &HashMap<WindowId, Browser>, mut event: UserEvent) -> UserEvent {
    if let UserEvent::Script { window, tab, view, .. } = &mut event
        && windows.get(window).is_none_or(|b| !b.has_tab(*tab))
        && let Some((id, now)) = windows.iter().find_map(|(id, b)| Some((*id, b.tab_of(*view)?)))
    {
        (*window, *tab) = (id, now);
    }
    event
}

/// One more normal window, beside the one in front, with the tabs of `session`.
fn open_beside(
    target: &EventLoopWindowTarget<UserEvent>,
    profile: &mut Profile,
    windows: &mut HashMap<WindowId, Browser>,
    primary: &mut Option<WindowId>,
    focused: &mut WindowId,
    session: Session,
) {
    let front = primary.and_then(|id| windows.get(&id));
    let beside = front.or_else(|| any_of_profile(windows));
    let config = beside.map_or_else(|| config::load_config(&profile.paths.config_file()), |b| b.config().clone());
    if beside.is_none() {
        profile.forget_own_pages(&config);
    }
    match profile.window(target, config, session, &[], beside, None) {
        Ok(b) => {
            *focused = b.window_id();
            *primary = Some(*focused);
            windows.insert(*focused, b);
        }
        Err(e) => tracing::error!("could not open a window: {e}"),
    }
}

/// A tab goes to another normal window, or to a new one. That window and the page are there before the tab
/// leaves its own, so nothing is lost when one of them can't. `at` is where it was dropped, and `place` where
/// the strip there made room for it. Returns the window that has it now.
#[allow(clippy::too_many_arguments)]
fn move_tab(
    target: &EventLoopWindowTarget<UserEvent>,
    profile: &mut Profile,
    windows: &mut HashMap<WindowId, Browser>,
    primary: &mut Option<WindowId>,
    focused: &mut WindowId,
    moves: &mut Moves,
    (from, tab): (WindowId, TabId),
    to: MoveTo,
    at: Option<Point>,
    place: Option<DropPlace>,
) -> Option<WindowId> {
    let source = windows.get(&from).filter(|b| b.can_move(tab, to))?;
    let there = match to {
        MoveTo::Window(number) => {
            windows.values().find(|b| b.is_normal() && b.number() == number).map(Browser::window_id)
        }
        MoveTo::NewWindow => {
            let empty = || Session { arriving: true, ..Default::default() };
            let session = at.map_or_else(empty, |at| source.window_at(at));
            match profile.window(target, source.config().clone(), session, &[], Some(source), None) {
                Ok(b) => {
                    let id = b.window_id();
                    windows.insert(id, b);
                    Some(id)
                }
                Err(e) => {
                    tracing::error!("could not open a window: {e}");
                    None
                }
            }
        }
    };
    let there = there?;
    let [Some(source), Some(window)] = windows.get_disjoint_mut([&from, &there]) else { return None };
    if !source.send_page(tab, window) {
        if to == MoveTo::NewWindow {
            window.stay_away();
        }
        return None;
    }
    let moved = source.give_tab(tab, window)?;
    let new = window.take_tab(moved, place);
    moves.begin((from, tab), (there, new));
    if let Some(at) = at.filter(|_| to != MoveTo::NewWindow && place.is_none()) {
        window.settle_at(new, at);
    }
    let _ = profile.proxy.send_event(UserEvent::TabMoved { window: from, tab });
    window.raise(None);
    (*primary, *focused) = (Some(there), there);
    Some(there)
}

fn main() {
    platform::search_only_the_system();
    if !branding::FROM_STORE
        && let Some((plan, program)) = update_install::helper_plan(std::env::args_os().skip(1))
    {
        if let Some(paths) = Paths::of_the_updater() {
            update_install::run_helper(&plan, &program, &paths.data_dir);
        }
        return;
    }
    let dir = std::env::current_dir().unwrap_or_default();
    let (command, unknown) = launch::parse_args(std::env::args_os().skip(1), &dir);
    let mut request = match command {
        launch::Command::Open(request) => request,
        info => {
            platform::attach_console();
            let text = if info == launch::Command::Help {
                launch::help_text(&launch::language())
            } else {
                launch::version_text()
            };
            println!("{text}");
            return;
        }
    };

    // Started again from its file, a copy from the Store could lose its package, and the profile with it.
    let raised = if branding::FROM_STORE {
        None
    } else {
        match platform::elevation::relaunch_as_person() {
            Ok(true) => return,
            Ok(false) => None,
            Err(e) => Some(e),
        }
    };

    // Read the hardware acceleration preference before anything else so the
    // platform layer can adjust the process environment while still single-threaded.
    let Some(paths) = Paths::resolve() else {
        eprintln!("{}: could not determine the user configuration directory", branding::APP_NAME);
        std::process::exit(1);
    };
    owner_only::protect_profile(&paths);
    request.activation = platform::activation_token();
    let mut instance = match launch::start(&paths.data_dir, &request) {
        Launch::First(instance) => instance,
        Launch::HandedOver => return,
        Launch::NotResponding => {
            eprintln!("{}: already running, but not responding", branding::APP_NAME);
            std::process::exit(1);
        }
    };
    let config = config::load_config(&paths.config_file());
    keys::use_changes(&config.shortcuts);
    if !branding::FROM_STORE
        && !request.private
        && request.app.is_none()
        && let Some(update) = update_install::take_staged(&paths.data_dir, &config.updates, &request.urls)
        && let Ok(helper) = update.start_helper()
    {
        // The helper opens the new version. It waits until this process has left the profile.
        helper.go();
        return;
    }
    platform::prepare_environment(config.performance.hardware_acceleration, &paths.data_dir);

    init_logging();
    platform::keep_hooks_out();
    tracing::info!("{} {} starting", branding::APP_NAME, branding::APP_VERSION);

    if let Some(e) = raised {
        tracing::warn!("still running as administrator: {e}");
    }
    if !unknown.is_empty() {
        // An address with its keys, or with a password, can be among them.
        let name = |arg: &String| if arg.contains(':') { navigation::redact_url_for_log(arg) } else { arg.clone() };
        let named: Vec<_> = unknown.iter().map(name).collect();
        tracing::warn!("ignored arguments: {}", named.join(" "));
    }

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    platform::keep_event_window();
    show_menu_bar(event_loop.create_proxy(), &config.language);
    let launch_proxy = Mutex::new(event_loop.create_proxy());
    instance.listen(move |request, handled| {
        if let Ok(proxy) = launch_proxy.lock() {
            let _ = proxy.send_event(UserEvent::Launch { request, handled });
        }
    });

    let quit_proxy = event_loop.create_proxy();
    platform::on_quit_signal(move || {
        let _ = quit_proxy.send_event(UserEvent::Quit);
    });

    let mut profile = Profile::new(paths.clone(), event_loop.create_proxy());
    let site = request.app.as_deref().filter(|_| !request.private);
    let first_window = if request.private {
        Browser::new_private(&event_loop, event_loop.create_proxy(), paths.clone(), &config, &request.urls)
    } else if let Some(app) = site.and_then(|id| profile.open_app(&event_loop, config.clone(), id, None)) {
        app
    } else {
        profile.open_window(&event_loop, config.clone(), &request.urls, None)
    };
    let first_window = match first_window {
        Ok(b) => b,
        Err(e) => {
            tracing::error!("{e}");
            eprintln!("{}: {e}", branding::APP_NAME);
            profile.shutdown();
            std::process::exit(1);
        }
    };

    let mut windows: HashMap<WindowId, Browser> = HashMap::new();
    let mut primary_window_id: Option<WindowId> = first_window.is_normal().then_some(first_window.window_id());
    let mut focused_window: WindowId = first_window.window_id();
    windows.insert(first_window.window_id(), first_window);

    // Off the cold-start path: private folders of a copy that crashed, and files that an older
    // version left readable by other people of this computer.
    let folders = paths.clone();
    let _ = std::thread::Builder::new().name("private-cleanup".into()).spawn(move || {
        owner_only::protect_files(&folders);
        let cleaned = private_mode::cleanup_orphaned_profiles();
        if cleaned > 0 {
            tracing::info!("cleaned up {cleaned} orphaned private session folder(s)");
        }
    });

    // `ending`: the whole browser closes, and every window comes back with the next start.
    let close_window = |windows: &mut HashMap<WindowId, Browser>,
                        primary: &mut Option<WindowId>,
                        id: WindowId,
                        ending: bool| {
        if let Some(mut browser) = windows.remove(&id) {
            let mut other = windows.iter_mut().find(|(_, b)| b.is_normal());
            if !ending
                && !browser.is_private()
                && let Some((_, other)) = &mut other
            {
                browser.hand_over_files(other);
            }
            browser.shutdown(ending || other.is_none(), ending);
            if *primary == Some(id) {
                *primary = other.as_ref().map(|(id, _)| **id);
            }
            if browser.leads()
                && !ending
                && !browser.is_private()
                && let Some((_, other)) = other
            {
                other.lead();
            }
            let private_profile = browser.take_private_profile();
            // Drop all web views & WebContext BEFORE removing the ephemeral directory.
            drop(browser);
            if let Some(profile) = private_profile {
                profile.cleanup_async();
            }
        }
    };

    let (mut moves, mut drags) = (Moves::default(), Drags::default());
    let mut restart: Option<Helper> = None;
    let mut ending: Option<Ending> = None;

    event_loop.run(move |event, target, control_flow| {
        let _handling = platform::Handling::start();
        let mut quit = false;
        let last_event = matches!(event, Event::LoopDestroyed);
        match event {
            // Every window is closed. A launch that comes now gets no answer: that copy opens a
            // window of its own as soon as this one has left the profile.
            _ if ending.is_some() => {}
            Event::Opened { urls } => {
                let urls = urls.into_iter().map(Into::into).collect();
                let request = LaunchRequest { urls, ..Default::default() }.checked();
                open_request(target, &mut profile, &mut windows, &mut primary_window_id, &mut focused_window, request);
            }
            Event::WindowEvent { window_id, event, .. } => match event {
                WindowEvent::CloseRequested => {
                    if !windows.get_mut(&window_id).is_some_and(Browser::asks_before_closing) {
                        close_window(&mut windows, &mut primary_window_id, window_id, false);
                    }
                }
                WindowEvent::Focused(true) => {
                    focused_window = window_id;
                    if let Some(b) = windows.get_mut(&window_id) {
                        if b.is_normal() {
                            primary_window_id = Some(window_id);
                        }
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
            Event::UserEvent(user_event) => match follow_page(&windows, moves.redirect(user_event)) {
                UserEvent::NewWindow => {
                    let front = primary_window_id.and_then(|id| windows.get(&id));
                    let (primary, focused) = (&mut primary_window_id, &mut focused_window);
                    if let Some(session) = front.map(Browser::new_window) {
                        open_beside(target, &mut profile, &mut windows, primary, focused, session);
                    } else {
                        // It is the first normal one, with its tabs.
                        open_request(target, &mut profile, &mut windows, primary, focused, LaunchRequest::default());
                    }
                }
                UserEvent::MoveTab { window, tab, to } => {
                    move_tab(
                        target,
                        &mut profile,
                        &mut windows,
                        &mut primary_window_id,
                        &mut focused_window,
                        &mut moves,
                        (window, tab),
                        to,
                        None,
                        None,
                    );
                }
                UserEvent::WindowSignal { window, signal: WindowEventSignal::Dragged(step, at) } => {
                    drags.step(&mut windows, window, step, at);
                }
                UserEvent::DropTab { window, tab, at } => {
                    // Its own window first: where the system doesn't say what covers what, that is in front.
                    let is_other = |b: &&Browser| b.window_id() != window && b.is_seen_at(at);
                    let is_home = windows.get(&window).is_some_and(|b| b.is_seen_at(at));
                    let other = windows.values().find(is_other).filter(|_| !is_home);
                    let to = other.map_or(MoveTo::NewWindow, |b| MoveTo::Window(b.number()));
                    if let Some(alone) = windows.get(&window).filter(|b| !b.can_move(tab, to)) {
                        alone.follow_its_tab(tab, at);
                    }
                    move_tab(
                        target,
                        &mut profile,
                        &mut windows,
                        &mut primary_window_id,
                        &mut focused_window,
                        &mut moves,
                        (window, tab),
                        to,
                        Some(at),
                        None,
                    );
                }
                UserEvent::TabMoved { window, tab } => moves.end((window, tab)),
                UserEvent::OpenPrivateWindow { urls } => {
                    let request = LaunchRequest { urls, private: true, ..Default::default() };
                    open_request(target, &mut profile, &mut windows, &mut primary_window_id, &mut focused_window, request);
                }
                UserEvent::Launch { request, handled } => {
                    open_request(target, &mut profile, &mut windows, &mut primary_window_id, &mut focused_window, request);
                    let _ = handled.send(());
                }
                UserEvent::Open(request) => {
                    open_request(target, &mut profile, &mut windows, &mut primary_window_id, &mut focused_window, request);
                }
                UserEvent::Quit | UserEvent::UninstallStarted { result: Ok(()), .. } => quit = true,
                UserEvent::Storage(ev) => {
                    for b in windows.values_mut().filter(|b| !b.is_private() && b.is_for_me(&ev)) {
                        b.handle_user_event(UserEvent::Storage(ev.clone()));
                    }
                }
                UserEvent::AdblockLoaded { window: None } => {
                    for b in windows.values_mut().filter(|b| !b.is_private()) {
                        b.handle_user_event(UserEvent::AdblockLoaded { window: None });
                    }
                }
                UserEvent::News { from, news } => {
                    for (_, b) in windows.iter_mut().filter(|(id, b)| **id != from && !b.is_private()) {
                        b.handle_user_event(UserEvent::News { from, news: news.clone() });
                    }
                }
                UserEvent::OpenWindow { session } => {
                    let (primary, focused) = (&mut primary_window_id, &mut focused_window);
                    open_beside(target, &mut profile, &mut windows, primary, focused, *session);
                }
                UserEvent::Menu(MenuChoice::Quit) => {
                    // As the close button of every window: one with several tabs may ask first.
                    for id in windows.keys().copied().collect::<Vec<_>>() {
                        if !windows.get_mut(&id).is_some_and(Browser::asks_before_closing) {
                            close_window(&mut windows, &mut primary_window_id, id, true);
                        }
                    }
                }
                UserEvent::Menu(choice) => {
                    if let Some(b) = windows.get_mut(&focused_window) {
                        b.handle_user_event(UserEvent::Menu(choice));
                    }
                }
                other => {
                    let here = event_window_id(&other).filter(|id| windows.contains_key(id));
                    // The window of a download closed, and another one goes on with it.
                    let heir = || other.download().and_then(|file| windows.iter().find(|(_, b)| b.has_download(file)));
                    match here.or_else(|| heir().map(|(&id, _)| id)).and_then(|id| windows.get_mut(&id)) {
                        Some(b) => b.handle_user_event(other),
                        None => other.let_go(),
                    }
                }
            },
            // The system ends the program (Quit in the Dock, end of the session).
            Event::LoopDestroyed => quit = true,
            Event::MainEventsCleared => {
                while let Some(dropped) = drags.next(&mut windows) {
                    let there = move_tab(
                        target,
                        &mut profile,
                        &mut windows,
                        &mut primary_window_id,
                        &mut focused_window,
                        &mut moves,
                        (dropped.from, dropped.tab),
                        dropped.to,
                        Some(dropped.at),
                        dropped.place,
                    );
                    drags.landed(&mut windows, dropped.from, dropped.to, there);
                }
                for b in windows.values_mut() {
                    b.flush();
                }
                drags.after_events(&mut windows);
            }
            _ => {}
        }

        // An update is ready: close every window as if the person had, then let the helper work.
        if let Some(helper) = windows.values_mut().find_map(Browser::take_restart) {
            restart = Some(helper);
            quit = true;
            windows.values_mut().filter(|b| !b.is_private()).for_each(Browser::will_restart);
        }
        if quit {
            let open: Vec<WindowId> = windows.keys().copied().collect();
            for id in open {
                close_window(&mut windows, &mut primary_window_id, id, true);
            }
        }
        let exiting: Vec<WindowId> =
            windows.iter().filter(|(_, b)| b.exit_requested()).map(|(&id, _)| id).collect();
        for id in exiting {
            close_window(&mut windows, &mut primary_window_id, id, false);
        }

        if windows.is_empty() {
            let ending = ending.get_or_insert_with(|| {
                profile.shutdown();
                Ending::start()
            });
            if last_event {
                ending.finish(platform::engine_ended);
            }
            let next = ending.step(platform::engine_ended);
            platform::wake_at(next);
            *control_flow = match next {
                Some(when) => ControlFlow::WaitUntil(when),
                None => {
                    if let Some(helper) = restart.take() {
                        helper.go();
                    }
                    ControlFlow::Exit
                }
            };
            return;
        }

        let now = Instant::now();
        let next_wake = windows.values_mut().filter_map(|b| b.tick(now)).chain(drags.wake_at()).min();
        platform::wake_at(next_wake);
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
        | UserEvent::CardPicture { window, .. }
        | UserEvent::DragPicture { window, .. }
        | UserEvent::TimeMachine { window, .. }
        | UserEvent::TabMemory { window, .. }
        | UserEvent::DrawerMoves { window }
        | UserEvent::WallpaperSoftened { window, .. }
        | UserEvent::DataCleared { window, .. }
        | UserEvent::KeyringAnswered { window, .. }
        | UserEvent::UpdateChecked { window, .. }
        | UserEvent::UpdateStep { window, .. }
        | UserEvent::MigrationLoaded { window, .. }
        | UserEvent::MigrationProgress { window, .. }
        | UserEvent::MigrationPreview { window, .. }
        | UserEvent::ListsChecked { window, .. }
        | UserEvent::DiagnosticsReady { window, .. }
        | UserEvent::DeferredNavigationAbort { window, .. }
        | UserEvent::UninstallStarted { window, .. }
        | UserEvent::WindowSignal { window, .. } => Some(*window),
        UserEvent::AdblockLoaded { window } => *window,
        UserEvent::Storage(_)
        | UserEvent::OpenWindow { .. }
        | UserEvent::NewWindow
        | UserEvent::MoveTab { .. }
        | UserEvent::DropTab { .. }
        | UserEvent::TabMoved { .. }
        | UserEvent::News { .. }
        | UserEvent::Menu(_)
        | UserEvent::OpenPrivateWindow { .. }
        | UserEvent::Open(_)
        | UserEvent::Quit
        | UserEvent::Launch { .. } => None,
    }
}
