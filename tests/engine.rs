//! What only the real engine of each system can answer, in a real window: scroll bars, colour
//! scheme, failed loads, clipboard, page menu and the windows of sites. `cargo test` skips it; run
//! it with `MB_ENGINE_TESTS=1 cargo test --test engine`. It uses the clipboard;
//! `MB_KEEP_CLIPBOARD=1` leaves out what does.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gunwale::config::Paths;
use gunwale::loads::LoadSeq;
use gunwale::page_scripts::{font_sizes, hide_boxes, image_address_at, style};
use gunwale::platform::{
    self, DownloadHooks, Engine, EngineOptions, PrivacyRequestPolicy, TabHooks, TabSignal, WebViewHost,
    WindowEventSignal, WindowThemeColors,
};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Window, WindowBuilder};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

/// Taller than the window, with an image in its middle and no colour scheme of its own.
const PAGE: &str = r#"<!doctype html><body style="margin:0;height:5000px">
<img src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7" style="position:fixed;left:25%;top:25%;width:50%;height:50%">
<textarea style="position:fixed;left:0;top:0;width:20%;height:20%"></textarea>"#;
const IMAGE: &str = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
const BAR_WIDTH: &str = "innerWidth - document.documentElement.clientWidth";
const DARK: &str = "matchMedia('(prefers-color-scheme: dark)').matches";

struct Step {
    name: &'static str,
    before: fn(&Window, &WebView),
    script: String,
    expected: String,
}

fn steps() -> Vec<Step> {
    let step = |name, before: fn(&Window, &WebView), script: &str, expected: &str| Step {
        name,
        before,
        script: script.to_string(),
        expected: expected.to_string(),
    };
    let mut steps = vec![
        step("pages see the dark theme", |_, _| {}, DARK, "true"),
        step("and the light one as soon as it is chosen", |w, v| set_theme(w, v, false), DARK, "false"),
        step("the image under the pointer is found", |_, _| {}, &image_address_at(0.5, 0.5), &format!("{IMAGE:?}")),
        step("and nothing where there is none", |_, _| {}, &image_address_at(0.1, 0.1), "\"\""),
        step("bars styled by the page keep their size", |_, v| style_bars(v), BAR_WIDTH, "20"),
        step("the person's styles get past the security policy of a site", |_, v| strict_site(v), &styled(), "[0,1,2]"),
        step("and its sizes grow with the fonts instead of being replaced", |_, _| {}, &sized(20, 14), "[12.5,14,20]"),
        step("until the person takes that back", |_, _| {}, &sized(16, 0), "[10,8,16]"),
    ];
    // On macOS it depends on the mouse and on a setting of the system.
    if !cfg!(target_os = "macos") {
        steps.insert(0, step("the scroll bar takes no room from the page", |_, _| {}, BAR_WIDTH, "0"));
    }
    steps
}

/// From now on the page lets no style element in, and it counts its sizes from 10 px.
fn strict_site(view: &WebView) {
    let _ = view.evaluate_script(
        "document.body.insertAdjacentHTML('beforeend', '<p id=a>text</p><p id=b style=\"font-size:.8rem\">small</p>\
         <p id=c style=\"font-size:1.6rem\">text</p>');document.documentElement.style.fontSize = '62.5%';\
         var m = document.createElement('meta');m.httpEquiv = 'Content-Security-Policy';m.content = \"style-src 'none'\";\
         document.head.appendChild(m);",
    );
}

/// How many of the two sheets for `#a` a style element gets in, and how many `style` does.
fn styled() -> String {
    let sheet = |name, css| style(name, css, false);
    format!(
        "(function(){{function width(){{return parseFloat(getComputedStyle(document.getElementById('a')).borderTopWidth);}}\
         var s=document.createElement('style');s.textContent='#a{{border-top:5px solid}}';document.head.appendChild(s);\
         var all=[width()];{};all.push(width());{};all.push(width());return all;}})()",
        sheet("one", "#a{border-top:1px solid"),
        sheet("two", "#a{border-top:2px solid}"),
    )
}

/// The sizes of the page, of its small text and of its text, after the person chose `size` and `min`.
fn sized(size: u32, min: u32) -> String {
    format!(
        "(function(){{{};return [document.documentElement,document.getElementById('b'),document.getElementById('c')]\
         .map(function(e){{return parseFloat(getComputedStyle(e).fontSize);}});}})()",
        font_sizes(size, min)
    )
}

fn set_theme(window: &Window, view: &WebView, dark: bool) {
    platform::apply_window_theme(window, WindowThemeColors { dark, dark_pages: dark, ..Default::default() });
    platform::set_page_theme(view, dark);
}

fn style_bars(view: &WebView) {
    let page = format!("{PAGE}<style>::-webkit-scrollbar{{width:20px}}</style>");
    view.load_html(&page).expect("the page loads");
}

/// What the engine told about a load, in order.
type Told = Rc<RefCell<Vec<&'static str>>>;

/// The hooks of a tab that only listens for failed loads.
fn failure_hooks(told: Told, report: impl Fn(String) + 'static) -> TabHooks {
    TabHooks {
        signal: Rc::new(move |signal| match signal {
            TabSignal::EngineErrorPage => told.borrow_mut().push("error page"),
            TabSignal::NavigationFailed { code, .. } => {
                told.borrow_mut().push("failed");
                report(code);
            }
            _ => {}
        }),
        loads: LoadSeq::default(),
        block: Rc::new(|_, _, _| Some(false)),
        when_rules_ready: Rc::new(|answer| answer()),
        filter_active: Rc::new(|_| false),
        opens_windows: Rc::new(|_| false),
        privacy_policy: Rc::new(PrivacyRequestPolicy::default),
        text: Rc::new(str::to_string),
        security_warnings: false,
    }
}

thread_local! {
    /// The downloads that ended, and where their files are.
    static ENDED: RefCell<Vec<(u64, Option<PathBuf>)>> = RefCell::default();
    /// Where the views that come next put their files.
    static FOLDER: RefCell<PathBuf> = RefCell::default();
}

fn download_hooks() -> DownloadHooks {
    DownloadHooks {
        start: Rc::new(|_, _| None),
        start_at: Rc::new(|_, path| (0, path)),
        progress: Rc::new(|_, _, _| true),
        finish: Rc::new(|id, whole, path| ENDED.with_borrow_mut(|all| all.push((id, path.filter(|_| whole))))),
        failed: Rc::new(|_, _| {}),
        unsure: Rc::new(|_| {}),
        by_url: Rc::new(|_| None),
        ask_before_download: Rc::new(|| false),
        folder: Rc::new(|| FOLDER.with_borrow(PathBuf::clone)),
    }
}

fn engine_of(chrome: &WebView, profile: &Path) -> Engine {
    Engine::new(chrome, &Paths::under(profile), download_hooks(), Rc::new(|| None))
}

/// An address where nothing listens.
fn closed_port() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    format!("http://{}/", listener.local_addr().expect("its address"))
}

/// What the Time Machine has to keep of a page, and what it must not.
const SAVED_PAGE: &str = "<!doctype html><title>app</title><link rel=stylesheet href=/s.css><h1>A lighthouse</h1>
<img src=/p.svg style='width:60px;height:60px' alt='The boat'><a href=/tides>Tides</a>
<input id=typed><script>document.getElementById('typed').value = 'SECRET'</script>";

/// The address of a page on a server of this computer. A page without one can't change it.
fn app_page() -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    let address = format!("http://{}/one", listener.local_addr().expect("its address"));
    let answer = |mut stream: std::net::TcpStream| {
        let mut asked = [0; 4096];
        let read = stream.read(&mut asked).unwrap_or_default();
        let asked = String::from_utf8_lossy(&asked[..read]);
        let (kind, page) = match asked.split(' ').nth(1) {
            Some("/s.css") => ("text/css", "h1 { color: rgb(1, 2, 3) }"),
            Some("/p.svg") => ("image/svg+xml", "<svg xmlns='http://www.w3.org/2000/svg' width='60' height='60'><circle r='9'/></svg>"),
            _ => ("text/html", SAVED_PAGE),
        };
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
    };
    // One for each connection: WebKit opens one ahead of the request, and where that one stayed empty the
    // server waited for it and the page never came.
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream));
        }
    });
    address
}

fn main() {
    if std::env::var_os("MB_ENGINE_TESTS").is_none() {
        println!("engine: skipped, MB_ENGINE_TESTS is not set");
        return;
    }
    #[cfg(windows)]
    fall::tell();
    println!("engine: version {}", wry::webview_version().unwrap_or_default());
    platform::prepare_environment(true, std::path::Path::new(""));
    let event_loop = EventLoopBuilder::<Option<String>>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window =
        WindowBuilder::new().with_inner_size(LogicalSize::new(800.0, 600.0)).build(&event_loop).expect("a window");
    let host = WebViewHost::new(&window);
    let profile = tempfile::tempdir().expect("a folder for the profile");
    let mut context = WebContext::new(Some(profile.path().to_path_buf()));
    let options = EngineOptions {
        switches: gunwale::config::Config::default().engine_switches(),
        is_chrome: false,
        is_private: false,
        dark_pages: true,
        remember_forms: true,
        block_third_party_cookies: false,
        block_webgl: false,
        webrtc_ip_protection: false,
        site_databases: true,
    };
    let loaded = proxy.clone();
    let builder = platform::configure_builder(WebViewBuilder::new_with_web_context(&mut context), options)
        .with_bounds(wry::Rect {
            position: tao::dpi::LogicalPosition::new(0, 0).into(),
            size: LogicalSize::new(800, 600).into(),
        })
        .with_html(PAGE)
        // What a tab answers when a site opens a window with a size.
        .with_new_window_req_handler(|_, _| NewWindowResponse::Allow)
        .with_on_page_load_handler(move |event, _| {
            if matches!(event, wry::PageLoadEvent::Finished) {
                let _ = loaded.send_event(None);
            }
        });
    let view = host.build(&window, builder).expect("a web view");
    platform::apply_window_theme(&window, WindowThemeColors::default());
    // As in the browser: the engine first, the views of the tabs later.
    let engine = engine_of(&view, profile.path());
    let mut tab: Option<WebView> = None;
    let mut app: Option<(platform::AddressWatch, WebView)> = None;
    let told = Told::default();

    let mut steps = steps().into_iter();
    let mut current: Option<Step> = None;
    let mut failed = 0;
    let mut check = move |name: &str, got: &str, expected: &str| {
        let ok = got == expected;
        failed += i32::from(!ok);
        println!(
            "engine: {} - {name}{}",
            if ok { "ok" } else { "FAILED" },
            if ok { String::new() } else { format!(": got {got}, want {expected}") }
        );
        failed
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut over = false;
    event_loop.run(move |event, target, flow| {
        let _alive = &profile;
        // On Windows tao still hands out what waits when the loop ends: all steps ran again then, in
        // pages that had the marks of the first time.
        if over {
            return;
        }
        match event {
            Event::UserEvent(answer) => {
                if let Some((_, page)) = &app {
                    if answer.is_none() {
                        page.evaluate_script("history.pushState(null, '', '/two')").expect("the page runs scripts");
                    }
                    // Also told while it loads: only the address of the end counts.
                    let there = page.url().is_ok_and(|url| url.ends_with("/two"));
                    if answer.is_some() && there && page.can_go_back().unwrap_or(false) {
                        check("an address that a page gives itself is told, and that it can go back", "", "");
                        snapshot(page, &mut check);
                        protected_video(page, &mut check);
                        app = None;
                        over = true;
                        *flow = ControlFlow::ExitWithCode(check("every step ran", "", "").min(1));
                    }
                    return;
                }
                if tab.is_some() {
                    let Some(code) = answer else { return };
                    tab = None;
                    // WebView2 has no status for a refused connection.
                    let refused = if cfg!(windows) { "ERR_FAILED" } else { "ERR_CONNECTION_REFUSED" };
                    check("a page that fails to load is reported", &code, refused);
                    // The end of the failed load comes before its failure: without the error page in
                    // front of it the browser took that end for a visit.
                    if cfg!(windows) {
                        let order = told.borrow().join(", ");
                        check("and known as an error page before it ends", &order, "error page, finished, failed");
                    }
                    let hooks = failure_hooks(Told::default(), |_| {});
                    let page = page_of_a_tab(&engine, &host, &window, &mut context, options, hooks);
                    tab_card(&page, &mut check);
                    drawer(&window, &page, &mut check);
                    later_script(&page, &mut check);
                    #[cfg(windows)]
                    another_window(target, &window, &page, &mut check);
                    drop(page);
                    ads(|hooks| page_of_a_tab(&engine, &host, &window, &mut context, options, hooks), &mut check);
                    #[cfg(windows)]
                    programs(|hooks| page_of_a_tab(&engine, &host, &window, &mut context, options, hooks), &mut check);
                    if std::env::var_os("MB_KEEP_CLIPBOARD").is_none() {
                        clipboard(&window, &view, &mut check);
                    }
                    #[cfg(not(windows))]
                    keyboard(&window, &mut check);
                    // On macOS sites get tabs instead.
                    #[cfg(not(target_os = "macos"))]
                    popup(&engine, &view, &mut check);
                    #[cfg(target_os = "linux")]
                    links(&mut check);
                    #[cfg(not(target_os = "macos"))]
                    video_in_full_screen(
                        |hooks| page_of_a_tab(&engine, &host, &window, &mut context, options, hooks),
                        &mut check,
                    );
                    #[cfg(windows)]
                    full_screen(target, &mut check);
                    #[cfg(windows)]
                    two_windows(target, &mut check);
                    #[cfg(windows)]
                    dragged_tab(target, &mut check);
                    #[cfg(windows)]
                    clearing(&engine, &view, &mut check);
                    #[cfg(not(windows))]
                    let _ = target;
                    let loaded = proxy.clone();
                    let builder = WebViewBuilder::new_with_web_context(&mut context)
                        .with_url(app_page())
                        .with_on_page_load_handler(move |event, _| {
                            if matches!(event, wry::PageLoadEvent::Finished) {
                                let _ = loaded.send_event(None);
                            }
                        });
                    let page = host.build(&window, platform::configure_builder(builder, options)).expect("the view of an app");
                    let moved = proxy.clone();
                    let signal = move |signal| {
                        if signal == TabSignal::AddressChanged {
                            let _ = moved.send_event(Some("address".to_string()));
                        }
                    };
                    app = Some((platform::watch_address(&page, Rc::new(signal)), page));
                    *flow = ControlFlow::WaitUntil(deadline);
                    return;
                }
                match (current.take(), answer) {
                    // WebKit on macOS escapes the slashes of its answers.
                    (Some(step), Some(answer)) => drop(check(step.name, &answer.replace("\\/", "/"), &step.expected)),
                    // The page of a step has loaded: its answer comes later.
                    (step @ Some(_), None) => {
                        current = step;
                        return;
                    }
                    (None, _) => {}
                }
                current = steps.next();
                match &current {
                    Some(step) => (step.before)(&window, &view),
                    None => {
                        let ends = Rc::clone(&told);
                        let builder = WebViewBuilder::new_with_web_context(&mut context)
                            .with_url(closed_port())
                            .with_on_page_load_handler(move |event, _| {
                                if matches!(event, wry::PageLoadEvent::Finished) {
                                    ends.borrow_mut().push("finished");
                                }
                            });
                        let failing = host
                            .build(&window, platform::configure_builder(builder, options))
                            .expect("the web view of a tab");
                        let report = proxy.clone();
                        let report = move |code| drop(report.send_event(Some(code)));
                        engine.attach_tab(&failing, failure_hooks(Rc::clone(&told), report));
                        tab = Some(failing);
                        *flow = ControlFlow::WaitUntil(deadline);
                        return;
                    }
                }
                // Time for the change of the step to reach the page.
                *flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(500));
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                if let Some(step) = &current {
                    let proxy = proxy.clone();
                    let send = move |answer| drop(proxy.send_event(Some(answer)));
                    view.evaluate_script_with_callback(&step.script, send).expect("the page runs scripts");
                }
                *flow = ControlFlow::WaitUntil(deadline);
            }
            _ if Instant::now() > deadline => {
                check("the page answers", "nothing", "an answer");
                over = true;
                *flow = ControlFlow::ExitWithCode(1);
            }
            Event::NewEvents(StartCause::Init) => *flow = ControlFlow::WaitUntil(deadline),
            _ => {}
        }
    });
}

/// This program itself hands out the text there.
#[cfg(target_os = "linux")]
fn pasted() -> String {
    gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).wait_for_text().unwrap_or_default().into()
}

/// The clipboard as another program sees it.
#[cfg(windows)]
fn pasted() -> String {
    let mut powershell = std::process::Command::new("powershell");
    let output = powershell.args(["-NoProfile", "-Command", "Get-Clipboard -Raw"]).output();
    String::from_utf8_lossy(&output.expect("the clipboard tool runs").stdout).trim_end().to_string()
}

/// Read here and not by `pbpaste`: that one waits for the program that copied, and it is this one, which
/// would be waiting for `pbpaste`.
#[cfg(target_os = "macos")]
fn pasted() -> String {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};

    // SAFETY: a constant of AppKit.
    let text = NSPasteboard::generalPasteboard().stringForType(unsafe { NSPasteboardTypeString });
    text.map(|text| text.to_string()).unwrap_or_default()
}

fn clipboard(window: &Window, view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    assert!(platform::copy_text(window, "https://a.example/?a=1&b=2"));
    check("copied text reaches other programs", &pasted(), "https://a.example/?a=1&b=2");
    platform::clear_copied_text(window, "a password", false);
    check("something copied later stays", &pasted(), "https://a.example/?a=1&b=2");
    assert!(platform::copy_secret(window, "a password"));
    check("a password can be pasted", &pasted(), "a password");
    check("and asks not to be kept", secret_marks(), "marked");
    platform::clear_copied_text(window, "a password", false);
    check("until it is cleared", &pasted(), "");
    assert!(platform::copy_text(window, "text"));
    check("other text has no mark", secret_marks(), "");
    platform::clear_copied_text(window, "text", false);
    page_menu(window, view, check);
}

/// Whether the clipboard tells the programs that keep a history of it to leave this out.
#[cfg(windows)]
fn secret_marks() -> &'static str {
    use windows::Win32::System::DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW};
    use windows::core::w;

    let names = [
        w!("ExcludeClipboardContentFromMonitorProcessing"),
        w!("CanIncludeInClipboardHistory"),
        w!("CanUploadToCloudClipboard"),
    ];
    // SAFETY: plain calls with names that end in zero.
    let marked = names.map(|name| unsafe { IsClipboardFormatAvailable(RegisterClipboardFormatW(name)) }.is_ok());
    if marked == [true; 3] { "marked" } else if marked == [false; 3] { "" } else { "only some" }
}

#[cfg(target_os = "linux")]
fn secret_marks() -> &'static str {
    let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
    let mark = clipboard.wait_for_contents(&gtk::gdk::Atom::intern("x-kde-passwordManagerHint"));
    if mark.is_some_and(|mark| mark.data() == b"secret") { "marked" } else { "" }
}

#[cfg(target_os = "macos")]
fn secret_marks() -> &'static str {
    let types = objc2_app_kit::NSPasteboard::generalPasteboard().types();
    let marked = types.is_some_and(|types| types.iter().any(|t| t.to_string() == "org.nspasteboard.ConcealedType"));
    if marked { "marked" } else { "" }
}

#[cfg(target_os = "linux")]
fn page_menu(_: &Window, view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    file_input(view, check);
}

/// Let the engine work until `done`.
#[cfg(target_os = "linux")]
fn wait_for(longest: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + longest;
    while !done() && Instant::now() < deadline {
        gtk::main_iteration_do(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(windows)]
fn wait_for(longest: Duration, mut done: impl FnMut() -> bool) {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage};

    let limit = Instant::now() + longest;
    while !done() && Instant::now() < limit {
        let mut message = MSG::default();
        // SAFETY: the usual message loop, on the thread of the window.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(target_os = "macos")]
fn wait_for(longest: Duration, mut done: impl FnMut() -> bool) {
    use objc2_foundation::{NSDate, NSRunLoop};

    let limit = Instant::now() + longest;
    while !done() && Instant::now() < limit {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
    }
}

/// A page only says that an element of it wants the whole monitor: the browser has to give it the window.
/// Nobody listened until 1.0-b8, and videos stayed under the tabs. (WebKit does it all itself on macOS.)
#[cfg(not(target_os = "macos"))]
fn video_in_full_screen(page_with: impl FnOnce(TabHooks) -> WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    let told = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&told);
    let signal = Rc::new(move |signal| {
        if let TabSignal::FullScreen(on) = signal {
            heard.borrow_mut().push(on);
        }
    });
    let page = page_with(TabHooks { signal, ..failure_hooks(Told::default(), |_| {}) });
    // Chromium refuses a page without the keyboard.
    page.focus().unwrap_or_default();
    page.evaluate_script("document.querySelector('img').requestFullscreen()").expect("the page runs scripts");
    wait_for(Duration::from_secs(5), || !told.borrow().is_empty());
    check("a page that wants the whole monitor is told", &format!("{:?}", told.borrow()), "[true]");
    // Not before the page knows that it has it.
    wait_for(Duration::from_millis(500), || false);
    page.evaluate_script(gunwale::page_scripts::LEAVE_FULL_SCREEN).expect("the page runs scripts");
    wait_for(Duration::from_secs(5), || told.borrow().len() > 1);
    check("and its end too", &format!("{:?}", told.borrow()), "[true, false]");
}

/// The window without a title bar of its own fills the monitor, and comes back to where it was, also when
/// it is maximized. Its inside had the size of the maximized window: the page ended above the taskbar.
#[cfg(windows)]
fn full_screen(
    target: &tao::event_loop::EventLoopWindowTarget<Option<String>>,
    check: &mut dyn FnMut(&str, &str, &str) -> i32,
) {
    let window = WindowBuilder::new().with_inner_size(LogicalSize::new(600.0, 400.0));
    let window = platform::configure_window_builder(window).build(target).expect("a window");
    platform::install_window_hooks(&window, Rc::new(|_| {}));
    let place = || format!("{:?} {:?}", window.inner_position().unwrap_or_default(), window.inner_size());
    let monitor = window.current_monitor().expect("a monitor");
    let whole = format!("{:?} {:?}", monitor.position(), monitor.size());
    let metrics = |fullscreen| platform::TitlebarMetrics { fullscreen, ..Default::default() };
    for (maximized, state) in [(false, "a window"), (true, "a maximized window")] {
        window.set_maximized(maximized);
        let mut before = String::new();
        // Windows moves the window to its place in steps.
        wait_for(Duration::from_millis(500), || std::mem::replace(&mut before, place()) == "never");
        // At once: the pages get their size from it.
        platform::set_full_screen(&window, metrics(true));
        check(&format!("{state} fills the monitor"), &place(), &whole);
        platform::set_full_screen(&window, metrics(false));
        check(&format!("{state} comes back to its place"), &place(), &before);
    }
}

/// A tab goes to another window with its page as it is.
#[cfg(windows)]
fn another_window(
    target: &tao::event_loop::EventLoopWindowTarget<Option<String>>,
    home: &Window,
    page: &WebView,
    check: &mut dyn FnMut(&str, &str, &str) -> i32,
) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GA_ROOT, GetAncestor};
    use wry::WebViewExtWindows;

    let window = WindowBuilder::new().with_inner_size(LogicalSize::new(500.0, 300.0)).build(target).expect("a window");
    let asked = |script: &str| {
        let (tell, told) = std::sync::mpsc::channel();
        page.evaluate_script_with_callback(script, move |answer| tell.send(answer).unwrap_or_default())
            .expect("the page runs scripts");
        let mut answer = String::new();
        wait_for(Duration::from_secs(5), || told.try_recv().map(|text| answer = text).is_ok());
        answer
    };
    asked("window.typed = 'half a letter'; window.beats = 0; setInterval(function () { beats++; }, 20); 0");
    let gone = WindowBuilder::new().with_visible(false).build(target).expect("a window");
    // SAFETY: here and below, a window of this thread, and a plain query about a live one.
    unsafe { DestroyWindow(HWND(gone.hwnd() as _)) }.expect("it ends");
    let refused = platform::move_page(page, &gone);
    let root = unsafe { GetAncestor(page.hwnd(), GA_ROOT) }.0 as isize;
    let stays = format!("{refused} {} {}", root == home.hwnd(), asked("typed"));
    check("a page that can't go stays as it is", &stays, "false true \"half a letter\"");
    let moved = platform::move_page(page, &window);
    let root = unsafe { GetAncestor(page.hwnd(), GA_ROOT) }.0 as isize;
    check("a page goes to another window", &format!("{moved} {}", root == window.hwnd()), "true true");
    let (before, start) = (asked("beats"), Instant::now());
    wait_for(Duration::from_secs(5), || start.elapsed() > Duration::from_millis(300));
    let runs = asked(&format!("typed + (beats > {before} ? ', and it goes on' : ', and it stands still')"));
    check("with everything in it", &runs, "\"half a letter, and it goes on\"");
    check("the keyboard stays with its window", &platform::refocus(&window).to_string(), "false");
    // As in the browser: a window never ends with a page in it. That takes the page away from the engine
    // without a word, and now and then the next page didn't load.
    let back = format!("{} {}", platform::move_page(page, home), asked("typed"));
    check("and back again", &back, "true \"half a letter\"");
}

/// The pointer takes a tab away from its strip, and its window hears of all that it does.
#[cfg(windows)]
fn dragged_tab(
    target: &tao::event_loop::EventLoopWindowTarget<Option<String>>,
    check: &mut dyn FnMut(&str, &str, &str) -> i32,
) {
    use base64::Engine;
    use gunwale::drag_look::{DrawnLook, Look};
    use gunwale::platform::DragStep;
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
    use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SendMessageW, WM_CANCELMODE, WM_LBUTTONUP, WM_MOUSEMOVE};

    let window = || {
        let builder = WindowBuilder::new().with_inner_size(LogicalSize::new(400.0, 300.0));
        let window = builder.build(target).expect("a window");
        platform::install_window_hooks(&window, Rc::new(|_| {}));
        window
    };
    let (other, window) = (window(), window());
    let hwnd = HWND(window.hwnd() as _);
    let picture = |width, height| {
        let mut file = std::io::Cursor::new(Vec::new());
        let blue = image::RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 255, 255]));
        blue.write_to(&mut file, image::ImageFormat::Png).expect("a picture");
        base64::engine::general_purpose::STANDARD.encode(file.into_inner())
    };
    let look = || {
        let (tab, card) = (picture(60, 20), picture(90, 80));
        let page = [1, 20, 88, 59];
        let (window, window_hot, round, paper) = (Some(card), [9, 9], 5.0, [255; 3]);
        let drawn = DrawnLook { tab, tab_hot: [9, 9], grab: 9.0, window, window_hot, page, round, paper };
        Look::read(&drawn).expect("a look")
    };
    let origin = window.inner_position().expect("a place");
    for (message, name) in [(WM_LBUTTONUP, "Drop"), (WM_CANCELMODE, "Cancel")] {
        let told: Rc<RefCell<Vec<DragStep>>> = Rc::default();
        let tell = Rc::clone(&told);
        let hears = move |signal| {
            if let WindowEventSignal::Dragged(step, _) = signal {
                tell.borrow_mut().push(step);
            }
        };
        let look = look();
        let size = look.page_size();
        let begins = platform::follow_pointer(&window, look, (origin.x, origin.y), None, false, Rc::new(hears));
        platform::show_dragged_page(&image::RgbImage::from_pixel(88, 59, image::Rgb([255, 0, 0])));
        // SAFETY: a live window of this thread.
        unsafe {
            for x in [20, 40, 60] {
                SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(1)), Some(LPARAM(x << 16 | x)));
            }
            // Right now: no button of a real mouse is down, and after a moment the drag would end by itself.
            SendMessageW(hwnd, message, Some(WPARAM(0)), Some(LPARAM(60 << 16 | 60)));
        }
        // Nothing comes after its end.
        wait_for(Duration::from_millis(300), || false);
        platform::let_go_of_pointer(false);
        let ends = told.borrow().iter().filter(|step| **step != DragStep::Move).count();
        let last = told.borrow().last().map(|step| format!("{step:?}")).unwrap_or_default();
        let is_fine = begins && size == Some((88, 59));
        check(&format!("a dragged tab: {name}"), &format!("{is_fine} {last} {ends}"), &format!("true {name} 1"));
    }
    // The engine can let the pointer go for the whole window. Another window that takes it ends the drag.
    let told: Rc<RefCell<Vec<DragStep>>> = Rc::default();
    let tell = Rc::clone(&told);
    let hears = move |signal| {
        if let WindowEventSignal::Dragged(step, _) = signal {
            tell.borrow_mut().push(step);
        }
    };
    platform::follow_pointer(&window, look(), (origin.x, origin.y), None, false, Rc::new(hears));
    // SAFETY: windows of this thread.
    let has_pointer = || unsafe { GetCapture() } == hwnd;
    let _ = unsafe { ReleaseCapture() };
    let lost = !has_pointer();
    // Less than the drag needs to see that no button is down.
    wait_for(Duration::from_millis(140), has_pointer);
    let again = format!("{lost} {}", has_pointer());
    check("a drag that lost the pointer takes it again", &again, "true true");
    unsafe { SetCapture(HWND(other.hwnd() as _)) };
    let ends = format!("{:?}", told.borrow().iter().filter(|step| **step != DragStep::Move).collect::<Vec<_>>());
    check("and ends when another window has it", &ends, "[Cancel]");
    let _ = unsafe { ReleaseCapture() };
    platform::let_go_of_pointer(false);
    // The next drag begins while the last one is still there: its window went along and is out of sight, over
    // the strip of another one.
    let begins = |window, grip| {
        platform::follow_pointer(window, look(), (origin.x, origin.y), grip, true, Rc::new(|_| {}));
    };
    begins(&window, Some((9, 9)));
    platform::drag_is_over(true);
    begins(&other, None);
    let mut cloaked = 0u32;
    // SAFETY: a live window of this thread, and a value that lives as long as the call.
    let timer_is_gone = unsafe {
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, std::ptr::from_mut(&mut cloaked).cast(), 4);
        KillTimer(Some(hwnd), 0x6477).is_err()
    };
    platform::let_go_of_pointer(false);
    check("a drag that never ended leaves nothing behind", &format!("{cloaked} {timer_is_gone}"), "0 true");
    let middle = (f64::from(origin.x) + 200.0, f64::from(origin.y) + 150.0);
    let seen = (platform::is_seen_at(&window, middle, None), platform::is_seen_at(&window, middle, Some(&window)));
    let name = "the window under the pointer is found, also behind the one that goes along";
    check(name, &format!("{seen:?}"), "(true, false)");
}

/// Only the active window may give its views the keyboard: that activates it.
#[cfg(windows)]
fn two_windows(
    target: &tao::event_loop::EventLoopWindowTarget<Option<String>>,
    check: &mut dyn FnMut(&str, &str, &str) -> i32,
) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::{Foundation::HWND, UI::Input::KeyboardAndMouse::SetActiveWindow};

    // Without a web view: its engine moves the focus on its own, a little later.
    let plain =
        || WindowBuilder::new().with_inner_size(LogicalSize::new(300.0, 200.0)).build(target).expect("a window");
    let (first, second) = (plain(), plain());
    let active = || format!("{} {}", platform::is_active(&first), platform::is_active(&second));
    for (window, name, expected) in
        [(&second, "a new window is the active one", "false true"), (&first, "until the other is again", "true false")]
    {
        // SAFETY: a live window of this thread.
        let _ = unsafe { SetActiveWindow(HWND(window.hwnd() as _)) };
        check(name, &active(), expected);
    }
}

/// What a person answered to a site can only be taken back by clearing it. The choices of the browser
/// in the same profile stay as they are.
#[cfg(windows)]
fn clearing(engine: &Engine, view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gunwale::platform::ClearKinds;
    use std::cell::Cell;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_KIND_CAMERA, COREWEBVIEW2_PERMISSION_STATE_ALLOW, COREWEBVIEW2_PREFERRED_COLOR_SCHEME,
        ICoreWebView2_13, ICoreWebView2Profile6,
    };
    use webview2_com::{GetNonDefaultPermissionSettingsCompletedHandler, SetPermissionStateCompletedHandler};
    use windows::core::{Interface, w};
    use wry::WebViewExtWindows;

    // SAFETY: here and below, the COM objects of a live web view, on its own thread.
    let profile = unsafe { view.webview().cast::<ICoreWebView2_13>().and_then(|view| view.Profile()) };
    let profile: ICoreWebView2Profile6 = profile.and_then(|profile| profile.cast()).expect("a profile");
    let answers = || {
        let count = Rc::new(Cell::new(None));
        let told = Rc::clone(&count);
        let done = GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |_, found| {
            let mut many = 0;
            if let Some(found) = found {
                unsafe { found.Count(&mut many)? };
            }
            told.set(Some(many));
            Ok(())
        }));
        unsafe { profile.GetNonDefaultPermissionSettings(&done) }.expect("the answers of the profile");
        wait_for(Duration::from_secs(5), || count.get().is_some());
        format!("{:?}", count.get())
    };
    let clear = |kinds| {
        let cleared = std::sync::Arc::new(std::sync::Mutex::new(None));
        let told = std::sync::Arc::clone(&cleared);
        engine.clear_data(view, kinds, Box::new(move |ok| *told.lock().unwrap() = Some(ok)));
        wait_for(Duration::from_secs(10), || cleared.lock().unwrap().is_some());
        assert_eq!(*cleared.lock().unwrap(), Some(true));
    };
    let choices = || {
        let (mut forms, mut passwords) = (Default::default(), Default::default());
        let mut colours = COREWEBVIEW2_PREFERRED_COLOR_SCHEME::default();
        unsafe {
            profile.IsGeneralAutofillEnabled(&mut forms).unwrap();
            profile.IsPasswordAutosaveEnabled(&mut passwords).unwrap();
            profile.PreferredColorScheme(&mut colours).unwrap();
        }
        format!("{} {} {}", forms.as_bool(), passwords.as_bool(), colours.0)
    };
    let allow = || {
        for site in [w!("https://a.test"), w!("https://b.test:8443")] {
            let allowed = Rc::new(Cell::new(false));
            let told = Rc::clone(&allowed);
            let done = SetPermissionStateCompletedHandler::create(Box::new(move |_| {
                told.set(true);
                Ok(())
            }));
            let (camera, yes) = (COREWEBVIEW2_PERMISSION_KIND_CAMERA, COREWEBVIEW2_PERMISSION_STATE_ALLOW);
            unsafe { profile.SetPermissionState(camera, site, yes, &done) }.expect("an answer");
            wait_for(Duration::from_secs(5), || allowed.get());
        }
    };
    allow();
    platform::remember_forms(view, false);
    let before = choices();
    check("the text of forms is not kept when the person doesn't want it", &before[..5], "false");
    clear(ClearKinds { cookies: true, history: true, forms: true, ..Default::default() });
    check("the answers to sites stay when other kinds of data go", &answers(), "Some(2)");
    clear(ClearKinds { permissions: true, ..Default::default() });
    check("and go with the exceptions of the sites", &answers(), "Some(0)");
    allow();
    clear(ClearKinds { everything: true, ..Default::default() });
    check("and with the profile", &answers(), "Some(0)");
    check("clearing the whole profile changes no choice of the browser", &choices(), &before);
}

thread_local! {
    /// The windows that pages wanted to open and that the engine let through.
    static WINDOWS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// A page as a tab has it, with everything that the engine gets for one.
fn page_of_a_tab(
    engine: &Engine,
    host: &WebViewHost,
    window: &Window,
    context: &mut WebContext,
    options: EngineOptions,
    hooks: TabHooks,
) -> WebView {
    let (tell, told) = std::sync::mpsc::channel();
    let builder = WebViewBuilder::new_with_web_context(context)
        .with_bounds(wry::Rect {
            position: tao::dpi::LogicalPosition::new(0, 0).into(),
            size: LogicalSize::new(800, 600).into(),
        })
        .with_html(PAGE)
        .with_new_window_req_handler(|url, _| {
            WINDOWS.with_borrow_mut(|all| all.push(url));
            NewWindowResponse::Deny
        })
        .with_on_page_load_handler(move |event, _| {
            if matches!(event, wry::PageLoadEvent::Finished) {
                tell.send(()).unwrap_or_default();
            }
        });
    let page = host.build(window, platform::configure_builder(builder, options)).expect("the page of a tab");
    engine.attach_tab(&page, hooks);
    wait_for(Duration::from_secs(10), || told.try_recv().is_ok());
    page
}

/// The card of a tab says what its process takes and shows its page. The number was missing on all
/// three systems until 1.0-b8, and nothing said so.
fn tab_card(view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    let (tell, told) = std::sync::mpsc::channel();
    platform::tab_memory(view, false, Box::new(move |memory| tell.send(memory).expect("the test waits")));
    let mut memory = None;
    wait_for(Duration::from_secs(10), || {
        memory = memory.or(told.try_recv().ok());
        memory.is_some()
    });
    let plausible = matches!(memory, Some(Some(now)) if now.mb > 5.0 && now.mb < 2000.0 && !now.shared);
    let said = if plausible { "a number".to_string() } else { format!("{memory:?}") };
    check("the process of a page says what it takes", &said, "a number");

    let (tell, told) = std::sync::mpsc::channel();
    platform::take_picture(view, false, Box::new(move |file| tell.send(file).expect("the test waits")));
    let mut picture = None;
    wait_for(Duration::from_secs(10), || {
        picture = picture.take().or(told.try_recv().ok());
        picture.is_some()
    });
    let small = picture.flatten().and_then(|file| gunwale::pictures::for_card(&file)).unwrap_or_default();
    let size = if (500..40_000).contains(&small.len()) { "small".to_string() } else { format!("{} bytes", small.len()) };
    check("and the page has a small picture", &size, "small");
}

/// The Time Machine reads a page and the files that the engine has of it, and leaves out what was
/// typed. Each engine gives them in a form of its own.
fn snapshot(view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gunwale::timemachine::files::PageFiles;
    use gunwale::timemachine::{CAPTURE, page::Capture};
    // The page may still be loading its files.
    let (tell, told) = std::sync::mpsc::channel();
    view.evaluate_script_with_callback("document.readyState", move |_| tell.send(()).unwrap_or_default()).expect("the page runs scripts");
    wait_for(Duration::from_secs(5), || told.try_recv().is_ok());
    let soon = Instant::now() + Duration::from_millis(700);
    wait_for(Duration::from_secs(1), || Instant::now() > soon);

    let (tell, told) = std::sync::mpsc::channel();
    platform::read_page(view, CAPTURE, Box::new(move |answer| drop(tell.send(answer))));
    let mut answer: Option<Option<String>> = None;
    wait_for(Duration::from_secs(10), || {
        answer = answer.take().or(told.try_recv().ok());
        answer.is_some()
    });
    let answer = answer.flatten().unwrap_or_default();
    check("a page is read for the Time Machine", if answer.contains("SECRET") { "with what was typed" } else { "" }, "");
    let Some(capture) = Capture::parse(&answer) else {
        check("and understood", &answer.chars().take(200).collect::<String>(), "a page");
        return;
    };
    let wanted = capture.wanted();
    let (tell, told) = std::sync::mpsc::channel();
    let _enough = platform::page_files(view, wanted.clone(), Box::new(move |files| drop(tell.send(files))));
    let mut files: Option<PageFiles> = None;
    wait_for(Duration::from_secs(10), || {
        files = files.take().or(told.try_recv().ok());
        files.is_some()
    });
    let page = capture.build(&files.unwrap_or_else(PageFiles::none).read(&wanted));
    let has = |what: &str| page.html.contains(what);
    let kept = [
        has("A lighthouse"),
        page.files.iter().any(|f| f.mime == "text/css" && String::from_utf8_lossy(&f.bytes).contains("rgb(1")),
        page.files.iter().any(|f| f.mime == "image/svg+xml"),
        page.links.iter().any(|l| l.url.ends_with("/tides")),
        !has("<script"),
    ];
    check("with its text, style, picture and links, and without scripts", &format!("{kept:?}"), "[true, true, true, true, true]");
}

/// A change of the ad blocker reaches the pages that an open view loads after it, also at once.
fn later_script(page: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    // Says which page answers too: without that a failure on macOS had two possible causes.
    const ASK: &str = "[document.later, location.pathname.slice(1), document.readyState].join(' ')";
    let mut arrives = |name: &str, place: &str| {
        let (tell, told) = std::sync::mpsc::channel();
        let mut answer = String::new();
        wait_for(Duration::from_secs(10), || {
            let tell = tell.clone();
            let _ = page.evaluate_script_with_callback(ASK, move |a| tell.send(a).unwrap_or_default());
            answer = told.try_iter().last().unwrap_or(std::mem::take(&mut answer));
            answer.ends_with(&format!("{place} complete\""))
        });
        check(name, &answer, &format!("\"loading {place} complete\""));
    };
    platform::run_at_start(page, "document.later = document.readyState + (document.body ? ' late' : '');");
    let address = app_page();
    page.load_url(&address).expect("the engine loads it");
    arrives("a script that comes later runs at the start of the next page", "one");
    page.load_url(&address.replace("/one", "/two")).expect("the engine loads it");
    arrives("and of the one after it", "two");
}

/// Which key systems the engine has for films that sites protect. Windows has to give keys for
/// Widevine: 1.0-b7.1 switched it off with `--disable-component-update`, and Netflix answered
/// D7701-1003. What WebKit offers depends on the system, so there it is only written down.
fn protected_video(view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    const ASK: &str = r#"window.keySystems = '';
(async () => {
  const video = [{ contentType: 'video/mp4;codecs="avc1.42E01E"' }];
  const said = [];
  for (const name of ['com.widevine.alpha', 'com.microsoft.playready', 'com.apple.fps', 'org.w3.clearkey']) {
    let answer = 'keys';
    try {
      const kinds = [{ initDataTypes: ['cenc', 'sinf', 'keyids'], videoCapabilities: video }];
      await (await navigator.requestMediaKeySystemAccess(name, kinds)).createMediaKeys();
    } catch (e) { answer = navigator.requestMediaKeySystemAccess ? e.name : 'no such interface'; }
    said.push(name + ': ' + answer);
  }
  window.keySystems = said.join(', ');
})()"#;
    view.evaluate_script(ASK).expect("the page runs scripts");
    let said = Rc::new(RefCell::new(String::new()));
    let deadline = Instant::now() + Duration::from_secs(15);
    while said.borrow().len() < 3 && Instant::now() < deadline {
        let soon = Instant::now() + Duration::from_millis(200);
        wait_for(Duration::from_secs(1), || Instant::now() > soon);
        let (tell, told) = std::sync::mpsc::channel();
        view.evaluate_script_with_callback("window.keySystems", move |answer| drop(tell.send(answer))).expect("the page runs scripts");
        wait_for(Duration::from_secs(2), || told.try_recv().map(|answer| said.replace(answer)).is_ok());
    }
    println!("engine: protected films - {}", said.borrow());
    if cfg!(windows) {
        let has = if said.borrow().contains("com.widevine.alpha: keys") { "keys".to_string() } else { said.borrow().clone() };
        check("protected films get keys from Widevine", &has, "keys");
    }
}

/// What the blocker stops leaves no broken picture and no empty frame. On Windows it is our handlers
/// that stop it, and the page of a frame was never asked about: the frames of ads were all there.
fn ads(page_with: impl FnOnce(TabHooks) -> WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use std::io::{Read, Write};

    const FRONT: &str = "<!doctype html><style>* { border: 0 }</style><img src='/ad/picture' width=80 height=60>\
        <iframe src='/ad/frame' width=80 height=60></iframe><iframe src='/frame' width=80 height=60></iframe>\
        <img src='/picture' width=80 height=60><iframe src='/go' width=80 height=60></iframe>\
        <script>setTimeout(() => open('/window'), 100)</script>";
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    let address = format!("http://{}", listener.local_addr().expect("its address"));
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let note = std::sync::Arc::clone(&asked);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0; 4096];
            let read = stream.read(&mut request).unwrap_or_default();
            let place = String::from_utf8_lossy(&request[..read]).split(' ').nth(1).unwrap_or_default().to_string();
            if place == "/go" {
                let _ = write!(stream, "HTTP/1.1 302 Found\r\nLocation: /ad/behind\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            let (kind, body) = match place.as_str() {
                "/" => ("text/html", FRONT),
                "/frame" => ("text/html", "<iframe src='/ad/inner'></iframe>"),
                "/picture" => ("image/svg+xml", "<svg xmlns='http://www.w3.org/2000/svg' width='80' height='60'/>"),
                _ => ("text/plain", ""),
            };
            note.lock().expect("the list").push(place);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });

    let stopped: Rc<RefCell<Vec<String>>> = Rc::default();
    let into = Rc::clone(&stopped);
    WINDOWS.take();
    let mut hooks = failure_hooks(Told::default(), |_| {});
    hooks.block = Rc::new(|url, _, _| Some(url.contains("/ad/")));
    hooks.signal = Rc::new(move |signal| {
        if let TabSignal::Blocked { shown: Some(url), .. } = signal {
            into.borrow_mut().push(url);
        }
    });
    let view = page_with(hooks);
    view.load_url(&address).expect("the engine loads it");
    let ads = ["picture", "frame", "inner"].map(|name| format!("{address}/ad/{name}"));
    if cfg!(windows) {
        let mut all = ads.to_vec();
        all.push(format!("{address}/ad/behind"));
        all.sort();
        wait_for(Duration::from_secs(10), || stopped.borrow().len() >= all.len());
        let mut told = stopped.take();
        told.sort();
        check("the blocker stops pictures and frames, also in a frame and behind a redirect", &told.join(" "), &all.join(" "));
        wait_for(Duration::from_secs(1), || false);
        let loaded: Vec<String> = asked.lock().expect("the list").iter().filter(|place| place.starts_with("/ad/")).cloned().collect();
        check("and nothing of them is asked for", &loaded.join(" "), "");
        let gesture = |place: &str| format!("{:?}", platform::gesture_for(&format!("{address}/{place}")));
        check("a page that opens a window by itself is told", &gesture("window"), "None");
        view.evaluate_script("open('/ours')").expect("the page runs scripts");
        wait_for(Duration::from_secs(1), || false);
        check("and the engine takes a script of ours for a gesture", &gesture("ours"), "InPage");
    } else {
        wait_for(Duration::from_secs(10), || asked.lock().expect("the list").iter().any(|place| place == "/ad/inner"));
        wait_for(Duration::from_secs(1), || false);
        check("a page opens no window by itself", &WINDOWS.take().join(" "), "");
        // WebKit takes a script of ours for a gesture of the person.
        view.evaluate_script("open('/ours')").expect("the page runs scripts");
        wait_for(Duration::from_secs(5), || WINDOWS.with_borrow(|all| !all.is_empty()));
        check("but it does after a gesture", &WINDOWS.take().join(" "), &format!("{address}/ours"));
    }
    view.evaluate_script(&hide_boxes(&ads)).expect("the page runs scripts");
    let (sent, told) = std::sync::mpsc::channel();
    let ask = move |heights| sent.send(heights).expect("the test waits");
    let heights = "[...document.querySelectorAll('img, iframe')].map(e => e.offsetHeight).join(' ')";
    view.evaluate_script_with_callback(heights, ask).expect("the page runs scripts");
    let mut seen = None;
    wait_for(Duration::from_secs(5), || {
        seen = seen.take().or(told.try_recv().ok());
        seen.is_some()
    });
    check("their boxes are gone, and only theirs", &seen.unwrap_or_default(), "\"0 0 60 60 60\"");
}

/// The engine keeps what a site gives only once, and a program ends although the engine never says so
/// (SmartScreen off): 1.0-b7.1 asked the site again, and showed "0 B" for two minutes.
#[cfg(windows)]
fn programs(page_with: impl FnOnce(TabHooks) -> WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gunwale::platform::PendingDownload;
    use std::io::{Read, Write};

    let program: Vec<u8> = b"MZ".iter().copied().chain((0..300_000u32).map(|n| (n % 251) as u8)).collect();
    let (listener, whole) = (std::net::TcpListener::bind("127.0.0.1:0").expect("a free port"), program.clone());
    let address = format!("http://{}", listener.local_addr().expect("its address"));
    std::thread::spawn(move || {
        let mut given = std::collections::HashSet::new();
        for mut stream in listener.incoming().flatten() {
            let mut asked = [0; 4096];
            let read = stream.read(&mut asked).unwrap_or_default();
            let name = String::from_utf8_lossy(&asked[..read]).split(' ').nth(1).unwrap_or_default().to_string();
            if name == "/page" {
                let page = "<a download href='/kept'>again</a>";
                let head = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}", page.len());
                let _ = write!(stream, "{head}\r\nConnection: close\r\n\r\n{page}");
                continue;
            }
            let (status, size) = if given.insert(name) { ("200 OK", whole.len()) } else { ("410 Gone", 0) };
            let kind = "application/octet-stream\r\nContent-Disposition: attachment; filename=\"setup (1).exe\"";
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(&whole[..size]);
        }
    });

    let offers: Rc<RefCell<Vec<PendingDownload>>> = Rc::default();
    let into = Rc::clone(&offers);
    let mut hooks = failure_hooks(Told::default(), |_| {});
    hooks.signal = Rc::new(move |signal| {
        if let TabSignal::DownloadRequested(request) = signal {
            into.borrow_mut().push(request);
        }
    });
    let folder = tempfile::tempdir().expect("a folder for files");
    let dest = folder.path().join("setup (1).exe");
    FOLDER.set(folder.path().to_path_buf());
    let view = page_with(hooks);
    let ask = |name: &str| {
        view.load_url(&format!("{address}/{name}")).expect("the engine loads it");
        wait_for(Duration::from_secs(10), || !offers.borrow().is_empty());
        offers.borrow_mut().pop().unwrap_or_default()
    };
    let files = || std::fs::read_dir(folder.path()).map_or(0, |files| files.count());

    let request = ask("kept");
    check("a file that a site gives is offered with its name", &request.suggested_name, "setup (1).exe");
    let take = |offer, id, dest: &Path, hooks: &DownloadHooks| platform::take_offer(offer, id, dest, false, hooks);
    let here = download_hooks();
    let taken = request.offer.is_some_and(|offer| take(offer, 7, &dest, &here));
    check("the engine writes it", &taken.to_string(), "true");
    let there = DownloadHooks {
        finish: Rc::new(|id, _, path| ENDED.with_borrow_mut(|all| all.push((id + 100, path)))),
        ..download_hooks()
    };
    let moves = |from, to| format!("{:?}", platform::move_downloads(Some(&view), from, to));
    let moved = [moves(&there, &here), moves(&here, &there), moves(&here, &there)].join(" ");
    check("it goes with its page, from the window that has it in its list", &moved, "[] [7] []");
    check("and the page stays for that long", &platform::has_downloads(&view).to_string(), "true");
    wait_for(Duration::from_secs(15), || {
        platform::check_downloads(Instant::now());
        ENDED.with_borrow(|all| !all.is_empty())
    });
    let ended = ENDED.take();
    check("a program ends, and that window hears of it", &format!("{ended:?}"), &format!("{:?}", [(107, Some(&dest))]));
    let same = std::fs::read(&dest).is_ok_and(|file| file == program);
    check("whole, with one request to the site", &same.to_string(), "true");
    check("and the page may go", &platform::has_downloads(&view).to_string(), "false");

    // Its page is in another window than its place in the list, and that one closes.
    let other = folder.path().join("other.exe");
    let taken = ask("other").offer.is_some_and(|offer| take(offer, 8, &other, &there));
    let handed = [platform::move_downloads(None, &there, &here), platform::move_downloads(None, &here, &there)];
    check("a window that closes hands over its list, wherever the pages are", &format!("{handed:?}"), "[[8], [8]]");
    platform::end_downloads(&[], &here);
    let before = platform::has_downloads(&view);
    platform::end_downloads(&[], &there);
    let ends = format!("{taken} {before} {}", platform::has_downloads(&view));
    check("a download ends with the window that shows it, and with no other", &ends, "true true false");
    let _ = std::fs::remove_file(other);
    ENDED.take();

    let request = ask("refused");
    request.offer.into_iter().for_each(platform::drop_offer);
    wait_for(Duration::from_millis(700), || false);
    check("what nobody wants is not written", &files().to_string(), "1");

    view.load_url(&format!("{address}/page")).expect("the engine loads it");
    let click = "document.links.length && document.links[0].click()";
    wait_for(Duration::from_secs(10), || {
        if offers.borrow().is_empty() {
            view.evaluate_script(click).expect("the page runs scripts");
            wait_for(Duration::from_millis(300), || false);
        }
        !offers.borrow().is_empty()
    });
    let refused = offers.borrow_mut().pop().map(|request| (request.url, request.offer));
    check("a link to a file that is gone doesn't stay silent", &format!("{refused:?}"), &format!("{:?}", Some((format!("{address}/kept"), None::<u64>))));

    // A tab that was opened for a file closes in the moment in which our own downloader has it.
    let request = ask("closed");
    let offered = request.offer.is_some();
    request.offer.into_iter().for_each(platform::drop_offer);
    drop(view);
    wait_for(Duration::from_secs(2), || false);
    check("nor when its tab closes at once", &format!("{offered} {}", files()), "true 1");
}

/// The sidebar opens over a page: the part under it is neither seen nor gets the pointer, and the page
/// has the size it had.
fn drawer(window: &Window, view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    view.evaluate_script("document.body.style.background = 'rgb(0, 255, 0)'").expect("the page runs scripts");
    let size = window.inner_size();
    let at = |x: f64| (x * window.scale_factor()) as u32;
    let mut there = |name: &str, x: f64, expected: &str| {
        let mut seen = "";
        wait_for(Duration::from_secs(5), || {
            seen = seen_at(window, view, x);
            seen == expected
        });
        check(name, seen, expected);
    };
    there("the page fills its view", 60.0, "page");
    let cut = platform::Cut { left: at(120.0), right: 0, width: size.width, height: size.height };
    platform::cut(view, cut);
    there("under the open sidebar there is no page", 60.0, "no page");
    there("and beside it there is", 200.0, "page");
    platform::cut(view, platform::Cut { left: 0, right: at(120.0), ..cut });
    there("the same on the right side", 740.0, "no page");
    there("where the left one is the page's again", 60.0, "page");
    platform::cut(view, platform::Cut::default());
    there("closed, the page has all of its view", 740.0, "page");
    let (sent, told) = std::sync::mpsc::channel();
    let ask = move |width| sent.send(width).expect("the test waits");
    view.evaluate_script_with_callback("innerWidth", ask).expect("the page runs scripts");
    let mut width = None;
    wait_for(Duration::from_secs(5), || {
        width = width.take().or(told.try_recv().ok());
        width.is_some()
    });
    check("and never had another size", &width.unwrap_or_default(), "800");
}

#[cfg(windows)]
fn seen_at(window: &Window, view: &WebView, x: f64) -> &'static str {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetWindowRgnBox, RGN_ERROR};
    use wry::WebViewExtWindows;
    let (mut part, x) = (RECT::default(), (x * window.scale_factor()) as i32);
    // SAFETY: the live window of the view.
    let whole = unsafe { GetWindowRgnBox(view.hwnd(), &mut part) } == RGN_ERROR;
    if whole || (part.left..part.right).contains(&x) { "page" } else { "no page" }
}

/// The window as GTK draws it: the page is green.
#[cfg(target_os = "linux")]
fn seen_at(window: &Window, _: &WebView, x: f64) -> &'static str {
    use gtk::prelude::WidgetExt;
    use tao::platform::unix::WindowExtUnix;
    let mut surface =
        gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 800, 600).expect("memory for a picture");
    {
        let canvas = gtk::cairo::Context::new(&surface).expect("a canvas");
        window.gtk_window().draw(&canvas);
    }
    let row = surface.stride() as usize * 400;
    let data = surface.data().expect("nobody else has the picture");
    let pixel = &data[row + x as usize * 4..][..3];
    if pixel[1] > 200 && pixel[0] < 40 && pixel[2] < 40 { "page" } else { "no page" }
}

#[cfg(target_os = "macos")]
fn seen_at(window: &Window, view: &WebView, x: f64) -> &'static str {
    use objc2_app_kit::{NSView, NSWindow};
    use objc2_foundation::NSPoint;
    use tao::platform::macos::WindowExtMacOS;
    use wry::WebViewExtMacOS;
    // SAFETY: the live window of the test, on its main thread.
    let window = unsafe { &*window.ns_window().cast::<NSWindow>() };
    let page = view.webview();
    let hit = window.contentView().and_then(|all| all.hitTest(NSPoint::new(x, 200.0)));
    let page: &NSView = &page;
    if hit.is_some_and(|hit| hit.isDescendantOf(page)) { "page" } else { "no page" }
}

/// What a site does to open a window, for example to sign in.
#[cfg(not(target_os = "macos"))]
const OPEN_WINDOW: &str = "open('about:blank', 'popup', 'width=300,height=200')";

/// It must not stay on the screen after the window of its page.
#[cfg(target_os = "linux")]
fn popup(engine: &Engine, _: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gtk::prelude::*;
    use wry::WebViewBuilderExtUnix;

    let windows = || gtk::Window::list_toplevels().iter().filter(|w| w.is_visible()).count();
    let before = windows();
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_default_size(800, 600);
    let page = WebViewBuilder::new().with_html(PAGE).build_gtk(&window).expect("a web view");
    engine.attach_tab(&page, failure_hooks(Told::default(), |_| {}));
    window.show_all();
    page.evaluate_script(OPEN_WINDOW).expect("the page runs scripts");
    wait_for(Duration::from_secs(10), || windows() == before + 2);
    check("a site opens a window of its own", &(windows() - before).to_string(), "2");
    // As the browser does: the views first.
    drop(page);
    // SAFETY: nothing uses the window after this.
    unsafe { window.destroy() };
    wait_for(Duration::from_secs(5), || windows() == before);
    check("and it closes with the window of its page", &(windows() - before).to_string(), "0");
}

/// A click of the person in the middle of a view, as GTK hands it over. WebKit does not tell which
/// keys were down in a click that a script made.
#[cfg(target_os = "linux")]
fn click(view: &impl gtk::prelude::IsA<gtk::Widget>, button: u32, keys: gtk::gdk::ModifierType) {
    use gtk::gdk::ffi;
    use gtk::glib::translate::ToGlibPtr;
    use gtk::prelude::*;

    let window = view.window().expect("the view is on screen");
    let pointer = window.display().default_seat().and_then(|seat| seat.pointer()).expect("a mouse");
    for kind in [ffi::GDK_BUTTON_PRESS, ffi::GDK_BUTTON_RELEASE] {
        // SAFETY: a new event of the kind that has these fields. It owns a reference to its window,
        // which `gdk_event_free` drops.
        unsafe {
            let event = ffi::gdk_event_new(kind);
            let fields = &mut *event.cast::<ffi::GdkEventButton>();
            fields.window = window.to_glib_full();
            fields.button = button;
            fields.state = keys.bits();
            (fields.x, fields.y) = (f64::from(view.allocated_width()) / 2.0, f64::from(view.allocated_height()) / 2.0);
            ffi::gdk_event_set_device(event, pointer.to_glib_none().0);
            gtk::ffi::gtk_widget_event(view.as_ref().to_glib_none().0, event);
            ffi::gdk_event_free(event);
        }
    }
}

/// What the browser is told about the keys that are pressed in its window.
#[cfg(not(windows))]
fn told_keys(window: &Window) -> Rc<RefCell<String>> {
    let told = Rc::new(RefCell::new(String::new()));
    let write = Rc::clone(&told);
    let hook = move |signal| {
        if let WindowEventSignal::Keys(pressed) = signal {
            *write.borrow_mut() = format!("{pressed:?}");
        }
    };
    platform::install_window_hooks(window, Rc::new(hook));
    told
}

/// The shortcuts are answered before a page sees the keys. The numbers are those of the keys.
#[cfg(target_os = "linux")]
fn keyboard(window: &Window, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gtk::gdk::keys::{Key, constants as key};
    use gtk::gdk::{ModifierType as Held, ffi};
    use gtk::glib::translate::ToGlibPtr;
    use gtk::prelude::*;
    use tao::platform::unix::WindowExtUnix;

    let told = told_keys(window);
    let window: &gtk::Window = window.gtk_window().upcast_ref();
    let surface = window.window().expect("the window is on screen");
    let keyboard = surface.display().default_seat().and_then(|seat| seat.keyboard()).expect("a keyboard");
    let mut press = |name: &str, key: Key, code: u16, held: Held, expected: &str| {
        // SAFETY: a new event of the kind that has these fields. It owns a reference to its window,
        // which `gdk_event_free` drops.
        unsafe {
            let event = ffi::gdk_event_new(ffi::GDK_KEY_PRESS);
            let fields = &mut *event.cast::<ffi::GdkEventKey>();
            fields.window = surface.to_glib_full();
            (fields.keyval, fields.hardware_keycode, fields.state) = (*key, code, held.bits());
            ffi::gdk_event_set_device(event, keyboard.to_glib_none().0);
            gtk::ffi::gtk_widget_event(window.upcast_ref::<gtk::Widget>().to_glib_none().0, event);
            ffi::gdk_event_free(event);
        }
        check(&format!("the browser answers {name}"), &told.take(), expected);
    };
    let (none, ctrl, shift, alt) = (Held::empty(), Held::CONTROL_MASK, Held::SHIFT_MASK, Held::MOD1_MASK);
    press("Ctrl+T", key::t, 28, ctrl, "Command(NewTab)");
    press("Ctrl+Shift+T", key::T, 28, ctrl | shift, "Command(ReopenClosedTab)");
    press("Ctrl+Shift+Tab", key::ISO_Left_Tab, 23, ctrl | shift, "Command(PreviousTab)");
    press("Ctrl and the plus on the right", key::KP_Add, 86, ctrl, "Command(ZoomIn)");
    press("Alt+Left", key::Left, 113, alt, "Command(Back)");
    press("F5", key::F5, 71, none, "Command(Reload)");
    press("not a T alone", key::t, 28, none, "");
    press("not Ctrl+C", key::c, 54, ctrl, "");
}

/// A key goes down in the window. `code` is the number of the key.
#[cfg(target_os = "macos")]
fn press_key(window: &Window, text: &str, code: u16, held: objc2_app_kit::NSEventModifierFlags) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEvent, NSEventType, NSWindow};
    use objc2_foundation::{NSPoint, NSString};
    use tao::platform::macos::WindowExtMacOS;

    let app = NSApplication::sharedApplication(MainThreadMarker::new().expect("the main thread"));
    // SAFETY: the live window of tao.
    let number = unsafe { &*(window.ns_window() as *const NSWindow) }.windowNumber();
    let text = NSString::from_str(text);
    let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown,
        NSPoint::new(0.0, 0.0),
        held,
        0.0,
        number,
        None,
        &text,
        &text,
        false,
        code,
    );
    app.sendEvent(&event.expect("an event"));
}

/// Copy, cut, paste and undo are items of the menu bar: without one their keys did nothing in pages.
#[cfg(target_os = "macos")]
fn menu_bar(window: &Window, view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use objc2_app_kit::NSEventModifierFlags as Held;
    use std::sync::{Arc, Mutex};

    let chosen = Arc::new(Mutex::new(String::new()));
    let write = Arc::clone(&chosen);
    platform::on_menu(move |choice| *write.lock().expect("no panic") = format!("{choice:?}"));
    platform::set_menu_bar(&str::to_string);
    press_key(window, "q", 12, Held::Command);
    check("Cmd+Q asks the browser to quit", &chosen.lock().expect("no panic"), "Quit");

    window.set_focus();
    view.focus().expect("the page has the keyboard");
    let answer = Rc::new(RefCell::new(None));
    let ask = |script: &str| {
        let write = Rc::clone(&answer);
        answer.take();
        // The callback of a view has to go to other threads, but it stays on this one.
        let write = objc2::MainThreadMarker::new().map(|mtm| dispatch2::MainThreadBound::new(write, mtm));
        let told = move |text: String| {
            if let (Some(write), Some(mtm)) = (&write, objc2::MainThreadMarker::new()) {
                *write.get(mtm).borrow_mut() = Some(text);
            }
        };
        view.evaluate_script_with_callback(script, told).expect("the page runs scripts");
        wait_for(Duration::from_secs(5), || answer.borrow().is_some());
        answer.take().unwrap_or_default()
    };
    let field = "var t=document.querySelector('textarea');t.focus();";
    ask(&format!("{field}t.value='one two';t.setSelectionRange(0, 3);t.value"));
    press_key(window, "c", 8, Held::Command);
    wait_for(Duration::from_secs(3), || pasted() == "one");
    check("Cmd+C copies in a page", &pasted(), "one");
    press_key(window, "a", 0, Held::Command);
    press_key(window, "x", 7, Held::Command);
    wait_for(Duration::from_secs(3), || pasted() == "one two");
    check("Cmd+A and Cmd+X take all of it", &pasted(), "one two");
    check("out of the page", &ask("t.value"), "\"\"");
    for _ in 0..2 {
        press_key(window, "v", 9, Held::Command);
    }
    let value = |wanted: &str| {
        let limit = Instant::now() + Duration::from_secs(3);
        while ask("t.value") != wanted && Instant::now() < limit {}
        ask("t.value")
    };
    check("Cmd+V pastes", &value("\"one twoone two\""), "\"one twoone two\"");
    press_key(window, "z", 6, Held::Command);
    check("Cmd+Z takes it back", &value("\"one two\""), "\"one two\"");
}

/// As on Linux.
#[cfg(target_os = "macos")]
fn keyboard(window: &Window, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use objc2_app_kit::NSEventModifierFlags as Held;

    let told = told_keys(window);
    let mut press = |name: &str, text: &str, code: u16, held: Held, expected: &str| {
        press_key(window, text, code, held);
        check(&format!("the browser answers {name}"), &told.take(), expected);
    };
    press("Cmd+T", "t", 17, Held::Command, "Command(NewTab)");
    press("Cmd+Shift+T", "T", 17, Held::Command | Held::Shift, "Command(ReopenClosedTab)");
    press("Ctrl+Tab", "\t", 48, Held::Control, "Command(NextTab)");
    press("Cmd+[", "[", 33, Held::Command, "Command(Back)");
    press("Cmd and the plus on the right", "+", 69, Held::Command, "Command(ZoomIn)");
    press("F5", "\u{f708}", 96, Held::Function, "Command(Reload)");
    press("not Option+Left", "\u{f702}", 123, Held::Option, "");
    press("not Cmd+C", "c", 8, Held::Command, "");
}

/// A link clicked with Ctrl or the middle button: the program is told, and the page stays where it is.
#[cfg(target_os = "linux")]
fn links(check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gtk::prelude::*;
    use gtk::gdk::ModifierType as Keys;
    use wry::{WebViewBuilderExtUnix, WebViewExtUnix};

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_default_size(400, 300);
    let html = "<title>links</title><a href='https://a.test/x' style='position:fixed;inset:0'>x</a>";
    let ready = Rc::new(std::cell::Cell::new(false));
    let loaded = Rc::clone(&ready);
    let page = WebViewBuilder::new()
        .with_html(html)
        .with_on_page_load_handler(move |event, _| loaded.set(matches!(event, wry::PageLoadEvent::Finished)))
        .build_gtk(&window)
        .expect("a web view");
    let told = Rc::new(RefCell::new(String::new()));
    let write = Rc::clone(&told);
    let signal = move |signal| {
        *write.borrow_mut() = match signal {
            TabSignal::OpenLink { url, click } => format!("{url} shift={}", click.shift),
            TabSignal::OpenTab(url) => format!("{url} on screen"),
            _ => String::new(),
        }
    };
    let asked = Rc::new(std::cell::Cell::new(0));
    let count = Rc::clone(&asked);
    platform::decide_navigation(
        &page,
        Rc::new(move |url| {
            count.set(count.get() + i32::from(url.contains("a.test")));
            !url.contains("a.test")
        }),
        Rc::new(signal),
    );
    window.show_all();
    wait_for(Duration::from_secs(10), || ready.get());
    // Until the page has been drawn there is nothing to click on.
    wait_for(Duration::from_millis(500), || false);
    let view = page.webview();
    for (name, button, keys, expected) in [
        ("Ctrl", 1, Keys::CONTROL_MASK, "https://a.test/x shift=false"),
        ("Ctrl and Shift", 1, Keys::CONTROL_MASK | Keys::SHIFT_MASK, "https://a.test/x shift=true"),
        ("the middle button", 2, Keys::empty(), "https://a.test/x shift=false"),
        ("the middle button and Shift", 2, Keys::SHIFT_MASK, "https://a.test/x shift=true"),
        ("Shift", 1, Keys::SHIFT_MASK, "https://a.test/x on screen"),
    ] {
        told.borrow_mut().clear();
        click(&view, button, keys);
        wait_for(Duration::from_secs(5), || !told.borrow().is_empty());
        check(&format!("a click on a link with {name}"), &told.borrow(), expected);
    }
    check("is not a load of the same tab", &asked.get().to_string(), "0");
    click(&view, 1, Keys::empty());
    wait_for(Duration::from_secs(5), || asked.get() > 0);
    check("an ordinary click is", &asked.get().to_string(), "1");
    drop(page);
    // SAFETY: nothing uses the window after this.
    unsafe { window.destroy() };
}

#[cfg(windows)]
fn popup(_: &Engine, view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    let closed = std::cell::Cell::new(0);
    view.evaluate_script(OPEN_WINDOW).expect("the page runs scripts");
    wait_for(Duration::from_secs(10), || {
        closed.set(platform::close_popups(view));
        closed.get() > 0
    });
    check("a site opens a window of its own", &closed.get().to_string(), "1");
    if closed.get() == 0 {
        return;
    }
    wait_for(Duration::from_secs(5), || platform::close_popups(view) == 0);
    check("and it closes with the window of its page", &platform::close_popups(view).to_string(), "0");
}

/// Click a file input and answer its dialog. The page writes what it is told in its title.
#[cfg(target_os = "linux")]
fn file_input(view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gtk::prelude::*;
    use webkit2gtk::WebViewExt;
    use wry::WebViewExtUnix;

    let wait = |done: &dyn Fn() -> bool| wait_for(Duration::from_secs(10), done);
    fn dialogs() -> Vec<gtk::FileChooserDialog> {
        let dialogs = gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast().ok());
        dialogs.filter(|d: &gtk::FileChooserDialog| d.is_visible()).collect()
    }

    const INPUT: &str = r#"<!doctype html><title>-</title><input type="file" accept="image/png"
        oncancel="document.title += ' cancel'" onchange="document.title += ' ' + this.files[0].name">"#;
    platform::attach_file_inputs(view, std::rc::Rc::new(str::to_string));
    let title = || view.webview().title().unwrap_or_default().to_string();
    let click = || view.evaluate_script("document.querySelector('input').click()").expect("the page runs scripts");
    let open = || {
        click();
        wait(&|| !dialogs().is_empty());
        dialogs().pop().expect("a dialog for the files")
    };
    view.load_html(INPUT).expect("the page loads");
    wait(&|| title() == "-");

    let dialog = open();
    let filters: Vec<_> = dialog.list_filters().iter().filter_map(|f| f.name()).collect();
    check("a file input offers all files too", &filters.join(" "), "fileChooser.accepted fileChooser.all");
    dialog.response(gtk::ResponseType::Cancel);
    wait(&|| title() != "-");
    check("the page hears that the dialog was cancelled", &title(), "- cancel");

    // Signs that mean something in an address.
    let file = tempfile::Builder::new().prefix("a%20b #1? ç").suffix(".png").tempfile().expect("a file to choose");
    let name = file.path().file_name().unwrap_or_default().to_string_lossy().into_owned();
    let dialog = open();
    dialog.set_filename(file.path());
    wait(&|| dialog.filename().as_deref() == Some(file.path()));
    dialog.response(gtk::ResponseType::Accept);
    wait(&|| title() != "- cancel");
    check("and gets the file that was chosen", &title(), &format!("- cancel {name}"));

    open();
    click();
    wait_for(Duration::from_millis(500), || false);
    check("a second click opens no other dialog", &dialogs().len().to_string(), "1");
    view.load_html(PAGE).expect("the page loads");
    wait(&|| dialogs().is_empty());
    check("the dialog leaves with its page", &dialogs().len().to_string(), "0");
}

/// Right-click an image and choose "Copy image", then a field and choose "Paste".
#[cfg(windows)]
fn page_menu(window: &Window, view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use gunwale::platform::{TabSignal, WebContextMenuInfo};
    use webview2_com::{CallDevToolsProtocolMethodCompletedHandler, ExecuteScriptCompletedHandler};
    use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
    use windows::Win32::System::Ole::CF_DIB;
    use windows::core::{HSTRING, w};
    use wry::WebViewExtWindows;

    let wait = |done: &dyn Fn() -> bool| wait_for(Duration::from_secs(5), done);
    let menu = Rc::new(RefCell::new(None));
    let seen = Rc::clone(&menu);
    platform::attach_page_menu(
        view,
        Rc::new(move |signal| {
            if let TabSignal::ContextMenu(info) = signal {
                *seen.borrow_mut() = Some(info);
            }
        }),
    );
    let right_click = |x: u32, y: u32| -> Option<WebContextMenuInfo> {
        for kind in ["mousePressed", "mouseReleased"] {
            let event = format!(r#"{{"type":"{kind}","button":"right","clickCount":1,"x":{x},"y":{y}}}"#);
            let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
            // SAFETY: a live web view, on its thread.
            unsafe {
                view.webview().CallDevToolsProtocolMethod(w!("Input.dispatchMouseEvent"), &HSTRING::from(event), &done)
            }
            .expect("a click");
        }
        wait(&|| menu.borrow().is_some());
        menu.take()
    };
    let info = right_click(300, 200);
    check("the menu knows the image", info.as_ref().and_then(|i| i.image_url.as_deref()).unwrap_or("no image"), IMAGE);
    check("and can copy it", &info.is_some_and(|i| i.can_copy_image).to_string(), "true");
    platform::copy_image(view, IMAGE, "");
    // SAFETY: no preconditions.
    let copied = || unsafe { IsClipboardFormatAvailable(CF_DIB.0.into()) }.is_ok();
    wait(&copied);
    check("the image reaches the clipboard", &copied().to_string(), "true");

    assert!(platform::copy_text(window, "pasted"));
    let info = right_click(40, 30);
    check("the menu knows a field", &info.is_some_and(|i| i.is_editable).to_string(), "true");
    check("and can paste there", &platform::paste_from_menu(view).to_string(), "true");
    let text = Rc::new(RefCell::new(String::new()));
    let limit = Instant::now() + Duration::from_secs(5);
    while text.borrow().as_str() != "\"pasted\"" && Instant::now() < limit {
        let (answered, answer) = (Rc::new(Cell::new(false)), Rc::clone(&text));
        let done = Rc::clone(&answered);
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |_, value| {
            *answer.borrow_mut() = value;
            done.set(true);
            Ok(())
        }));
        // SAFETY: a live web view, on its thread.
        unsafe { view.webview().ExecuteScript(w!("document.querySelector('textarea').value"), &handler) }
            .expect("the page runs scripts");
        wait(&|| answered.get());
    }
    check("the text reaches the page without a question", &text.borrow(), "\"pasted\"");
}

/// Open the menu of an image as AppKit does and choose "Copy image address".
#[cfg(target_os = "macos")]
fn page_menu(window: &Window, view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use objc2::{MainThreadOnly, msg_send};
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem};
    use objc2_app_kit::{NSUserInterfaceItemIdentification, NSView};
    use objc2_foundation::{NSDate, NSPoint, NSRunLoop, NSString};
    use wry::WebViewExtMacOS;

    menu_bar(window, view, check);
    platform::extend_page_menu(std::rc::Rc::new(str::to_string));
    let view = view.webview();
    let page: &NSView = &view;
    let menu = NSMenu::new(view.mtm());
    let copy_image = NSMenuItem::new(view.mtm());
    copy_image.setIdentifier(Some(&NSString::from_str("WKMenuItemIdentifierCopyImage")));
    menu.addItem(&copy_image);
    let middle = NSPoint::new(page.bounds().size.width / 2.0, page.bounds().size.height / 2.0);
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::RightMouseDown,
        page.convertPoint_toView(middle, None),
        NSEventModifierFlags::empty(),
        0.0,
        0,
        None,
        0,
        1,
        1.0,
    )
    .expect("a mouse event");
    // SAFETY: the method takes a menu and an event and returns nothing.
    let _: () = unsafe { msg_send![&*view, willOpenMenu: &*menu, withEvent: &*event] };
    let title = menu.itemAtIndex(1).map(|item| item.title().to_string()).unwrap_or_default();
    check("the menu of an image offers its address", &title, "contextMenu.copyImageUrl");
    if !title.is_empty() {
        menu.performActionForItemAtIndex(1);
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(2.0));
        check("and copies it", &pasted(), IMAGE);
    }
}

/// Says where the program fell, before it does: the runner of GitHub gives only the code.
#[cfg(windows)]
mod fall {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AddVectoredExceptionHandler(first: u32, handler: unsafe extern "system" fn(*mut *mut Record) -> i32) -> *mut c_void;
        fn RtlCaptureStackBackTrace(skip: u32, count: u32, frames: *mut *mut c_void, hash: *mut u32) -> u16;
        fn GetModuleHandleExW(flags: u32, address: *const c_void, module: *mut *mut c_void) -> i32;
        fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
    }
    #[repr(C)]
    struct Record {
        code: u32,
        flags: u32,
        next: *mut Record,
        address: *mut c_void,
        count: u32,
        info: [usize; 15],
    }
    fn place(address: *const c_void) -> String {
        let (mut module, mut name) = (std::ptr::null_mut(), [0u16; 260]);
        unsafe {
            if GetModuleHandleExW(6, address, &mut module) == 0 {
                return format!("{address:p}");
            }
            let length = GetModuleFileNameW(module, name.as_mut_ptr(), 260) as usize;
            let path = String::from_utf16_lossy(&name[..length]);
            format!("{}+{:#x}", path.rsplit('\\').next().unwrap_or_default(), address as usize - module as usize)
        }
    }
    unsafe extern "system" fn handler(pointers: *mut *mut Record) -> i32 {
        unsafe {
            let record = &**pointers;
            if record.code == 0xc000_0005 {
                println!("fell at {} ({} {:#x})", place(record.address), record.info[0], record.info[1]);
                let mut frames = [std::ptr::null_mut(); 40];
                let count = RtlCaptureStackBackTrace(0, 40, frames.as_mut_ptr(), std::ptr::null_mut());
                for frame in &frames[..count as usize] {
                    println!("   {}", place(*frame));
                }
                println!("{}", std::backtrace::Backtrace::force_capture());
            }
        }
        0
    }
    pub fn tell() {
        unsafe { AddVectoredExceptionHandler(1, handler) };
    }
}
