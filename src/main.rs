//! Entry point: logging, preferences, the storage thread, multi-window
//! `tao` event loop (normal + isolated Private Browsing windows) and
//! zero-idle-CPU wakeup scheduling.

// No console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use gunwale::app::tab_drag::{self, Lands, TabDrag, Under};
use gunwale::app::{Browser, UserEvent, waiting_session, window_of};
use gunwale::config::{self, Config, Paths, Session};
use gunwale::favicons::{self, Fetcher, SharedFavicons};
use gunwale::launch::{self, Launch, LaunchRequest};
use gunwale::navigation;
use gunwale::owner_only;
use gunwale::private_mode::{self, Ending};
use gunwale::storage::{self, StorageHandle, StorageThread};
use gunwale::timemachine::library::Handle as TimeMachine;
use gunwale::update_install::{self, Helper};
use gunwale::platform::{self, MenuChoice};
use gunwale::ipc::DragStep;
use gunwale::tabs::{TabGroupId, TabId};
use gunwale::{autofill, branding, i18n, keys, profiles};
use tao::event::{ElementState, Event, MouseButton, WindowEvent};
use gunwale::webapps::{WebApp, WebApps};
use gunwale::webview::ViewError;
use tao::dpi::PhysicalPosition;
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
        let mut browser = self.window(target, config, session, urls, beside, None)?;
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

/// A normal window that is open answers, see [`launch::window_for`]. Else one is created, as for private ones.
fn open_request(
    target: &EventLoopWindowTarget<UserEvent>,
    profile: &mut Profile,
    windows: &mut HashMap<WindowId, Browser>,
    primary: &mut Option<WindowId>,
    focused: &mut WindowId,
    LaunchRequest { urls, private, app, activation, .. }: LaunchRequest,
) {
    if let Some(id) = app.filter(|_| !private)
        && open_app(target, profile, windows, focused, &id, activation.as_deref())
    {
        return;
    }
    let saved_config = |paths: &Paths| config::load_config(&paths.config_file());
    let normal = primary.filter(|id| windows.contains_key(id));
    let others = windows.iter().filter(|(id, b)| b.is_normal() && Some(**id) != normal).map(|(id, _)| *id);
    let open: Vec<_> = normal.into_iter().chain(others).map(|id| (id, windows[&id].is_on_this_desktop())).collect();
    if !private
        && let Some(b) = launch::window_for(&open, !urls.is_empty()).and_then(|id| windows.get_mut(&id))
    {
        b.open_links(&urls);
        b.raise(activation.as_deref());
        return;
    }
    let opened = if private {
        let front = windows.get(&normal.unwrap_or(*focused));
        let config = front.map_or_else(|| saved_config(&profile.paths), |b| b.config().clone());
        Browser::new_private(target, profile.proxy.clone(), profile.paths.clone(), &config, &urls)
    } else if let Some(beside) = normal.and_then(|id| windows.get(&id)) {
        profile.window(target, beside.config().clone(), Session::default(), &urls, Some(beside), None)
    } else {
        let beside = any_of_profile(windows);
        let config = beside.map_or_else(|| saved_config(&profile.paths), |b| b.config().clone());
        profile.open_window(target, config, &urls, beside)
    };
    match opened {
        Ok(b) => {
            if activation.is_some() || !private {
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

/// Give a tab a window of its own, `at` a place of the screen or where the system puts it. Returns the
/// window. The tab stays where it is when none could be opened.
fn own_window(
    target: &EventLoopWindowTarget<UserEvent>,
    profile: &mut Profile,
    windows: &mut HashMap<WindowId, Browser>,
    from: WindowId,
    tab: TabId,
    at: Option<PhysicalPosition<i32>>,
) -> Option<WindowId> {
    let beside = windows.get(&from).filter(|b| b.gives_tab(tab))?;
    if beside.is_all_there_is(tab) {
        beside.place_window(at, None);
        return None;
    }
    let mut new = profile
        .window(target, beside.config().clone(), waiting_session(), &[], Some(beside), None)
        .inspect_err(|e| tracing::error!("could not open a window: {e}"))
        .ok()?;
    new.place_window(at, beside.free_size());
    if at.is_none() {
        new.show_beside(beside);
    }
    let from = windows.get_mut(&from)?;
    Browser::move_tab(from, &mut new, tab, None, true);
    new.raise(None);
    let id = new.window_id();
    windows.insert(id, new);
    Some(id)
}

/// The pointer moved with a tab, or let it go. `drag` is there from the first move to the end.
/// Returns the window that is in front after it, if another one is.
fn drag_tab(
    target: &EventLoopWindowTarget<UserEvent>,
    profile: &mut Profile,
    windows: &mut HashMap<WindowId, Browser>,
    drag: &mut Option<TabDrag>,
    (window, tab): (WindowId, TabId),
    (step, outside, grab): (DragStep, bool, (f64, f64)),
) -> Option<WindowId> {
    if drag.as_ref().is_some_and(|d| (d.from, d.tab) != (window, tab)) {
        end_drag(windows, drag);
    }
    let from = windows.get(&window).filter(|b| b.has_tab(tab));
    let (Some(from), Some(pointer)) = (from.filter(|_| step != DragStep::Cancel), from.and_then(Browser::pointer)) else {
        end_drag(windows, drag);
        return None;
    };
    let held = drag.get_or_insert_with(|| TabDrag::new(window, tab, grab));
    if held.asked.is_some() {
        return None;
    }
    let under = match platform::under_pointer(windows.values().map(Browser::window)).map(|w| w.id()) {
        None => Under::Elsewhere,
        Some(id) if id == window => Under::TheSame,
        Some(id) => Under::Ours(id, windows.get(&id).is_some_and(Browser::is_normal)),
    };
    let lands = tab_drag::lands(under, outside, from.gives_tab(tab), from.is_all_there_is(tab));
    if lands != held.lands {
        if let Lands::Into(before) = held.lands
            && let Some(before) = windows.get(&before)
        {
            before.hide_drop();
        }
        held.lands = lands;
        from.show_drag(lands);
    }
    let drop = step == DragStep::Drop;
    if let Lands::Into(id) = lands
        && let Some(into) = windows.get(&id)
    {
        into.show_drop(pointer, from.is_pinned(tab), drop);
        if drop {
            // Its strip answers (`drop_tab`).
            held.asked = Some(id);
            held.hide_plate();
            return None;
        }
    }
    if !drop {
        held.show_plate(target, from, pointer);
        return None;
    }
    let at = held.place(from, pointer);
    end_drag(windows, drag);
    if lands == Lands::OwnWindow { own_window(target, profile, windows, window, tab, Some(at)) } else { None }
}

/// Nothing of the drag stays on the screen.
fn end_drag(windows: &HashMap<WindowId, Browser>, drag: &mut Option<TabDrag>) {
    let Some(drag) = drag.take() else { return };
    if let Lands::Into(id) = drag.lands
        && let Some(into) = windows.get(&id)
    {
        into.hide_drop();
    }
    if let Some(from) = windows.get(&drag.from) {
        from.show_drag(Lands::Stays);
    }
}

/// The strip of `into` has said where the tab goes that was let go over it.
fn drop_tab(
    windows: &mut HashMap<WindowId, Browser>,
    drag: &mut Option<TabDrag>,
    into: WindowId,
    index: usize,
    group: Option<TabGroupId>,
) -> Option<WindowId> {
    let (from, tab) = drag.as_ref().filter(|d| d.asked == Some(into)).map(|d| (d.from, d.tab))?;
    end_drag(windows, drag);
    let [Some(from), Some(to)] = windows.get_disjoint_mut([&from, &into]) else { return None };
    if !Browser::move_tab(from, to, tab, Some(index), false) {
        return None;
    }
    if let Some(group) = group {
        to.join_group(tab, group, index);
    }
    to.raise(None);
    Some(into)
}

fn main() {
    platform::search_only_the_system();
    if let Some(code) = platform::helper(std::env::args_os().skip(1)) {
        std::process::exit(code);
    }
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
    let main_paths = paths.clone();
    let paths = match request.profile.take() {
        None => paths,
        Some(name) => match profiles::Profiles::load(&paths).find(&name).filter(|_| platform::has_profiles()) {
            Some(profile) => {
                profiles::enter(&profile.id);
                paths.of_profile(&profile.id)
            }
            None => {
                // It can come from a shortcut that was left behind, with a site that only that one had.
                let text = i18n::t(&launch::language(), "profiles.gone");
                platform::say(&text.replace("{name}", &gunwale::workspaces::clean_name(&name)));
                request.app = None;
                paths
            }
        },
    };
    owner_only::protect_profile(&paths);
    request.activation = platform::activation_token();
    let mut instance = match launch::start(&paths.data_dir, &request) {
        Launch::First(instance) => instance,
        Launch::HandedOver(other) => {
            if let Some(other) = other.filter(|_| std::env::args_os().len() == 1) {
                launch::tell_of_other_copy(&other);
            }
            return;
        }
        Launch::NotResponding => {
            eprintln!("{}: already running, but not responding", branding::APP_NAME);
            platform::say(&i18n::t(&launch::language(), "launch.notAnswering"));
            std::process::exit(1);
        }
    };
    let config = config::load_config(&paths.config_file());
    keys::use_changes(&config.shortcuts);
    if !branding::FROM_STORE
        && profiles::here().is_none()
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
    let mut drag: Option<TabDrag> = None;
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
        profiles::erase_leftovers(&main_paths);
    });

    // `ending`: the whole browser closes, and every window comes back with the next start.
    let close_window = |windows: &mut HashMap<WindowId, Browser>,
                        primary: &mut Option<WindowId>,
                        id: WindowId,
                        ending: bool| {
        if let Some(mut browser) = windows.remove(&id) {
            let other = windows.iter_mut().find(|(_, b)| b.is_normal());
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
                // The system knows one program and not its profiles: links belong to the main one.
                if profiles::here().is_some() {
                    if let Err(e) = profiles::open(None, &request.urls) {
                        tracing::error!("the main profile did not get a link: {e}");
                    }
                    return;
                }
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
                WindowEvent::Resized(_) => {
                    if let Some(b) = windows.get_mut(&window_id) {
                        b.resized();
                    }
                }
                WindowEvent::ScaleFactorChanged { .. } => {
                    if let Some(b) = windows.get_mut(&window_id) {
                        b.scale_changed();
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
                UserEvent::News { from, news } => {
                    for (_, b) in windows.iter_mut().filter(|(id, b)| **id != from && !b.is_private()) {
                        b.handle_user_event(UserEvent::News { from, news: news.clone() });
                    }
                }
                UserEvent::OpenWindow { .. } | UserEvent::NewWindow => {
                    if let Some(beside) = primary_window_id.and_then(|id| windows.get(&id)) {
                        let config = beside.config().clone();
                        let session = match user_event {
                            UserEvent::OpenWindow { session } => *session,
                            _ => gunwale::app::new_tab_session(&config),
                        };
                        match profile.window(target, config, session, &[], Some(beside), None) {
                            Ok(b) => {
                                b.show_beside(beside);
                                focused_window = b.window_id();
                                primary_window_id = Some(focused_window);
                                windows.insert(focused_window, b);
                            }
                            Err(e) => tracing::error!("could not open a window: {e}"),
                        }
                    } else if matches!(user_event, UserEvent::NewWindow) {
                        // Only private windows or those of sites are open: this is a start of the browser.
                        let request = LaunchRequest::default();
                        open_request(target, &mut profile, &mut windows, &mut primary_window_id, &mut focused_window, request);
                    }
                }
                UserEvent::ExtensionWindow { window, app, size } => {
                    if let Some(beside) = windows.get(&window) {
                        let config = beside.config().clone();
                        match profile.window(target, config, Session::default(), &[], Some(beside), Some(app)) {
                            Ok(b) => {
                                b.place_over(beside, size);
                                b.raise(None);
                                focused_window = b.window_id();
                                windows.insert(focused_window, b);
                            }
                            Err(e) => tracing::error!("could not open the window of an extension: {e}"),
                        }
                    }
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
                UserEvent::TabLeaves { window, tab } => {
                    let own = own_window(target, &mut profile, &mut windows, window, tab, None);
                    if let Some(id) = own {
                        (focused_window, primary_window_id) = (id, Some(id));
                    }
                }
                UserEvent::TabDrag { window, tab, step, outside, grab } => {
                    let step = (step, outside, grab);
                    let front = drag_tab(target, &mut profile, &mut windows, &mut drag, (window, tab), step);
                    if let Some(id) = front {
                        (focused_window, primary_window_id) = (id, Some(id));
                    }
                }
                UserEvent::TabDropHere { window, index, group } => {
                    if let Some(id) = drop_tab(&mut windows, &mut drag, window, index, group) {
                        (focused_window, primary_window_id) = (id, Some(id));
                    }
                }
                mut other => {
                    // It was on its way while its tab went to another window.
                    if let Some((window, tab)) = other.from_tab()
                        && !windows.get(window).is_some_and(|b| b.has_tab(tab))
                        && let Some((now_in, _)) = windows.iter().find(|(_, b)| b.is_normal() && b.has_tab(tab))
                    {
                        *window = *now_in;
                    }
                    if let Some(win_id) = event_window_id(&other)
                        && let Some(b) = windows.get_mut(&win_id)
                    {
                        b.handle_user_event(other);
                    }
                }
            },
            // The system ends the program (Quit in the Dock, end of the session).
            Event::LoopDestroyed => quit = true,
            Event::MainEventsCleared => {
                for b in windows.values_mut() {
                    b.flush();
                }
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
        if drag.as_ref().is_some_and(|d| !windows.contains_key(&d.from) || d.asked.is_some_and(|id| !windows.contains_key(&id))) {
            end_drag(&windows, &mut drag);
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
        let next_wake = windows.values_mut().filter_map(|b| b.tick(now)).min();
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
        | UserEvent::TimeMachine { window, .. }
        | UserEvent::EngineAnswers { window, .. }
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
        | UserEvent::DefaultBrowserAsked { window, .. }
        | UserEvent::DefaultBrowser { window, .. }
        | UserEvent::MemoryNow { window, .. }
        | UserEvent::AdblockLoaded { window }
        | UserEvent::ListsChecked { window, .. }
        | UserEvent::DiagnosticsReady { window, .. }
        | UserEvent::DeferredNavigationAbort { window, .. }
        | UserEvent::UninstallStarted { window, .. }
        | UserEvent::ExtensionPanel { window, .. }
        | UserEvent::ExtensionWindow { window, .. }
        | UserEvent::Extensions { window, .. }
        | UserEvent::TabLeaves { window, .. }
        | UserEvent::FileDropped { window, .. }
        | UserEvent::TabDrag { window, .. }
        | UserEvent::TabDropHere { window, .. }
        | UserEvent::WindowSignal { window, .. } => Some(*window),
        UserEvent::Storage(_)
        | UserEvent::OpenWindow { .. }
        | UserEvent::NewWindow
        | UserEvent::News { .. }
        | UserEvent::Menu(_)
        | UserEvent::OpenPrivateWindow { .. }
        | UserEvent::Open(_)
        | UserEvent::Quit
        | UserEvent::Launch { .. } => None,
    }
}
