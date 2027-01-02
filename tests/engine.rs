//! What only the real engine of each system can answer, in a real window: scroll bars, colour
//! scheme, failed loads, clipboard, page menu, the windows of sites and what a page asks. `cargo test` skips it; run
//! it with `MB_ENGINE_TESTS=1 cargo test --test engine`. It uses the clipboard;
//! `MB_KEEP_CLIPBOARD=1` leaves out what does.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gunwale::adblock::AdBlocker;
use gunwale::config::Paths;
use gunwale::consumption::{self, Kind};
use gunwale::loads::LoadSeq;
use gunwale::page_scripts::{self, font_sizes, hide_boxes, image_address_at, style};
use gunwale::platform::{
    self, DownloadHooks, Engine, EngineOptions, PrivacyRequestPolicy, TabHooks, TabSignal, WebViewHost,
    WindowThemeColors,
};
#[cfg(not(windows))]
use gunwale::platform::WindowEventSignal;
use gunwale::prompts::{Question, Reply, settle};
use gunwale::webview::{Home, House, Owner};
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
        step("a tab answers in the whole height of its row, up to the edge", |_, v| tab_strip(v), MISSED_CLICKS, "\"\""),
        // It loads the page that the rest of the test needs.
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

/// The tabs of the top bar, with its own styles.
fn tab_strip(view: &WebView) {
    let html = include_str!("../ui/chrome/index.html");
    let row = html.find("<body>").zip(html.find("<div class=\"row\" id=\"tool-row\"")).map(|(from, to)| &html[from..to]);
    let tab = "<div class=tab><span class=tab-icon></span><span class=tab-title>Tab</span><button class=tab-close>x</button></div>";
    let row = row.expect("the row of the tabs").replace("role=\"tablist\">", &format!("role=tablist>{}", tab.repeat(3)));
    let styles = [include_str!("../ui/shared/tokens.css"), include_str!("../ui/chrome/styles.css")].concat();
    view.load_html(&format!("<!doctype html><style>{styles}</style>{row}")).expect("the page loads");
}

/// Where a click misses the tab that is drawn there or beside it, in every look of the strip. The empty
/// part of the row still has to be free: it moves the window.
const MISSED_CLICKS: &str = r#"(function () {
  var root = document.documentElement, tabs = document.querySelectorAll(".tab"), missed = [];
  var at = function (x, y) { var e = document.elementFromPoint(x, y); return e && e.closest(".tab, button"); };
  [["standard", 40, 34, 46], ["compact", 43, 37, 49]].forEach(function (layout) {
    ["comfortable", "compact", "spacious"].forEach(function (density, i) {
      ["pills", "attached", "underline"].forEach(function (style) {
        // `app.js` sets the height that Rust says.
        root.style.setProperty("--chrome-h", layout[i + 1] + (layout[0] === "standard" ? 48 : 1) + "px");
        Object.assign(root.dataset, { layout: layout[0], density: density, tabStyle: style });
        var middle = tabs[1].getBoundingClientRect(), close = tabs[1].lastChild.getBoundingClientRect();
        var name = [layout[0], density, style].join(" ");
        for (var y = 0; y < layout[i + 1]; y++) {
          if (at(middle.left + 20, y) !== tabs[1]) missed.push(name + " y=" + y);
          if (at(tabs[2].getBoundingClientRect().right + 150, y)) missed.push(name + " empty y=" + y);
        }
        if (at(0, 0) !== tabs[0] && layout[0] === "standard") missed.push(name + " corner");
        if (at(close.left + 5, close.top + 5) !== tabs[1].lastChild) missed.push(name + " close");
        if (document.getElementById("tabs").scrollHeight > document.getElementById("tabs").clientHeight) missed.push(name + " scrolls");
      });
    });
  });
  return missed.join(", ");
})()"#;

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
    /// How far the downloads were at the last look.
    static FAR: Cell<(u64, Option<u64>)> = const { Cell::new((0, None)) };
}

fn downloads() -> DownloadHooks {
    DownloadHooks {
        start: Rc::new(|_, name| Some((9, FOLDER.with_borrow(|dir| dir.parent().map(|_| dir.join(name)))?))),
        start_at: Rc::new(|_, path| (0, path)),
        progress: Rc::new(|_, received, total| {
            FAR.set((received, total));
            true
        }),
        finish: Rc::new(|id, whole, path| ENDED.with_borrow_mut(|all| all.push((id, path.filter(|_| whole))))),
        failed: Rc::new(|_, _| {}),
        unsure: Rc::new(|_| {}),
        by_url: Rc::new(|_| None),
        ask_before_download: Rc::new(|| false),
        folder: Rc::new(|| FOLDER.with_borrow(PathBuf::clone)),
    }
}

fn engine_of(chrome: &WebView, profile: &Path) -> Engine {
    Engine::new(chrome, &Paths::under(profile), downloads(), Rc::new(|| None), None)
}

/// What a page knows about its tab and its window.
fn home(window: &Window) -> Owner {
    let house = House {
        window: window.id(),
        blocker: Rc::new(AdBlocker::new(false, &[])),
        privacy: Rc::default(),
        downloads: downloads(),
    };
    Home::new(1, Rc::new(house))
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

/// Says whether it can speak for the tab that opened it, and closes when it is told to. Before that it can
/// open a window of its own, as some do for the second step.
const SIGN_IN_PAGE: &str = "<title>Sign in</title><script>
  var ear = window.webkit && webkit.messageHandlers && webkit.messageHandlers.ipc;
  document.cookie = 'session=yes';
  opener.postMessage(ear || window.ofTheTab ? 'as the tab' : 'signed in', '*');
  onmessage = function (e) {
    if (e.data === 'second step') open('/second-step', 'second', 'width=300,height=200');
    if (e.data === 'done') { document.title = 'Both steps'; document.cookie = 'steps=2' }
    if (!e.data) window.close();
  };
</script>";
const SECOND_STEP_PAGE: &str = "<title>Second step</title><script>opener.postMessage('done', '*'); window.close()</script>";
/// Opens a window without a click.
const PUSHY_PAGE: &str = "<title>Pushy</title><script>open('/one', 'popup', 'width=300,height=200')</script>";

/// Asks for the animation between two states of itself, as YouTube does when a video opens.
const ANIMATED_STATE: &str = "<title>before</title><body><h1 id=h>one</h1><script>
  addEventListener('load', () => setTimeout(() => {
    const change = () => { h.textContent = 'two' };
    if (document.startViewTransition) document.startViewTransition(change).finished.finally(() => document.title = 'changed');
    else { change(); document.title = 'changed' }
  }, 100));
</script>";
/// Asks for the animation to the next page, and replaces the style sheets that scripts added first, as a
/// page may.
const ANIMATED_PAGE: &str = "<title>before</title><style>@view-transition { navigation: auto }</style>one<script>
  addEventListener('load', () => setTimeout(() => { document.adoptedStyleSheets = []; location.href = '/animated-next' }, 100));
</script>";
const ANIMATED_NEXT: &str = "<style>@view-transition { navigation: auto }</style>two<script>
  addEventListener('load', () => setTimeout(() => document.title = 'arrived', 500));
</script>";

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
            Some("/opener") => ("text/html", "<script>onmessage = function (e) { document.title = e.data + ' ' + new URL(e.origin).hostname }</script>"),
            Some("/sign-in") => ("text/html", SIGN_IN_PAGE),
            Some("/second-step") => ("text/html", SECOND_STEP_PAGE),
            Some("/pushy") => ("text/html", PUSHY_PAGE),
            Some("/animated-state") => ("text/html", ANIMATED_STATE),
            Some("/animated-page") => ("text/html", ANIMATED_PAGE),
            Some("/animated-next") => ("text/html", ANIMATED_NEXT),
            Some("/no-colour") => {
                std::thread::sleep(Duration::from_secs(1));
                ("text/html", "a page that names no colour")
            }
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
        is_ours: false,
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
    let deadline = Instant::now() + Duration::from_secs(700);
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
                #[cfg(windows)]
                if let Ok(size) = std::env::var("MB_WINDOWS_HAS_TEXT_SIZE") {
                    text_size(&window, &view, size.parse().ok(), &mut check);
                    over = true;
                    *flow = ControlFlow::ExitWithCode(check("every step ran", "", "").min(1));
                    return;
                }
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
                        plays_out_of_sight(page, &mut check);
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
                    #[cfg(target_os = "linux")]
                    hidden_page(&page, &mut check);
                    #[cfg(target_os = "linux")]
                    view_transitions(
                        &page_of_a_tab(&engine, &host, &window, &mut context, options, failure_hooks(Told::default(), |_| {})),
                        &mut check,
                    );
                    drawer(&window, &page, &mut check);
                    later_script(&page, &mut check);
                    drop(page);
                    canvas(&engine, &host, &window, &view, options, &mut check);
                    own_files(&engine, &host, &window, options, &mut check);
                    dark_websites(&host, &window, options, &mut check);
                    ads(|hooks| page_of_a_tab(&engine, &host, &window, &mut context, options, hooks), &mut check);
                    questions(|hooks| page_of_a_tab(&engine, &host, &window, &mut context, options, hooks), &mut check);
                    #[cfg(not(target_os = "macos"))]
                    text_size(&window, &view, None, &mut check);
                    #[cfg(windows)]
                    programs(|hooks| page_of_a_tab(&engine, &host, &window, &mut context, options, hooks), &mut check);
                    #[cfg(not(windows))]
                    files(&engine, |hooks| page_of_a_tab(&engine, &host, &window, &mut context, options, hooks), &mut check);
                    if std::env::var_os("MB_KEEP_CLIPBOARD").is_none() {
                        clipboard(&window, &view, &mut check);
                        #[cfg(target_os = "linux")]
                        pasted_picture(
                            &page_of_a_tab(&engine, &host, &window, &mut context, options, failure_hooks(Told::default(), |_| {})),
                            &mut check,
                        );
                    }
                    #[cfg(not(windows))]
                    keyboard(&window, &mut check);
                    #[cfg(target_os = "macos")]
                    popup(&engine, &host, (&window, &view), options, &mut check);
                    #[cfg(target_os = "macos")]
                    private_session(&host, &window, options, &mut check);
                    #[cfg(not(target_os = "macos"))]
                    popup(&engine, &window, &view, &mut check);
                    #[cfg(not(windows))]
                    {
                        let mut page = |script: &str| {
                            let builder = WebViewBuilder::new_with_web_context(&mut context)
                                .with_url(app_page().replace("127.0.0.1", "localhost"))
                                .with_initialization_script(script);
                            host.build(&window, platform::configure_builder(builder, options)).expect("a page")
                        };
                        passkeys(&window, &mut page, &mut check);
                        pictures_without_avif(&mut page, &mut check);
                    }
                    #[cfg(target_os = "linux")]
                    wheel_at_the_edge(&view, &mut check);
                    #[cfg(target_os = "linux")]
                    steady_cursor(&window, &view, &mut check);
                    #[cfg(target_os = "linux")]
                    links(&mut check);
                    #[cfg(not(target_os = "macos"))]
                    video_in_full_screen(
                        |hooks| page_of_a_tab(&engine, &host, &window, &mut context, options, hooks),
                        &mut check,
                    );
                    #[cfg(target_os = "linux")]
                    whole_columns(&mut check);
                    #[cfg(target_os = "linux")]
                    room_for_the_sidebar(
                        &page_of_a_tab(&engine, &host, &window, &mut context, options, failure_hooks(Told::default(), |_| {})),
                        &mut check,
                    );
                    #[cfg(target_os = "linux")]
                    picture_in_full_screen(
                        &page_of_a_tab(&engine, &host, &window, &mut context, options, failure_hooks(Told::default(), |_| {})),
                        &mut check,
                    );
                    all_processes(&view, &mut check);
                    #[cfg(windows)]
                    full_screen(target, &mut check);
                    #[cfg(windows)]
                    two_windows(target, &mut check);
                    #[cfg(windows)]
                    another_desktop(target, &mut check);
                    #[cfg(windows)]
                    clearing(&engine, &view, &mut check);
                    #[cfg(windows)]
                    extensions(&host, &window, options, &mut check);
                    another_window(
                        target,
                        |window, hooks| {
                            let host = WebViewHost::new(window);
                            let page = page_of_a_tab(&engine, &host, window, &mut context, options, hooks);
                            (host, page)
                        },
                        &mut check,
                    );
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
                        engine.attach_tab(&failing, failure_hooks(Rc::clone(&told), report), home(&window));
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

/// A page gets the picture that is pasted in it (#40), and only then.
#[cfg(target_os = "linux")]
fn pasted_picture(page: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gtk::gdk_pixbuf::{Colorspace, Pixbuf};
    use webkit2gtk::WebViewExt;
    use wry::WebViewExtUnix;

    // `later` runs once the engine has pasted, and before the browser can have given the picture.
    const FIELDS: &str = r#"<!doctype html><title>-</title><p id="field" contenteditable>a</p><input id="other"><script>
        var later = "";
        addEventListener("paste", function () { setTimeout(later); }, true);
        field.onpaste = other.onpaste = function (e) {
            var data = e.clipboardData, file = data && data.files[0], what = file ? file.type : data && data.getData("text/plain");
            document.title += " " + this.id + (e.isTrusted ? ":" : " from us:") + (what || "nothing");
            e.preventDefault();
        };</script>"#;
    let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
    let title = || page.webview().title().unwrap_or_default().to_string();
    let paste = |later: &str, script: &str| {
        page.load_html(FIELDS).expect("the page loads");
        wait_for(Duration::from_secs(10), || title() == "-");
        page.evaluate_script(&format!("later = '{later}'; field.focus(); {script}")).expect("the page runs scripts");
        if script.is_empty() {
            page.webview().execute_editing_command("Paste");
        }
        std::thread::sleep(Duration::from_millis(200));
        wait_for(Duration::from_millis(700), || false);
        let got = title();
        page.load_html("<title>over</title>").expect("the page loads");
        wait_for(Duration::from_secs(10), || title() == "over");
        got
    };
    let picture = Pixbuf::new(Colorspace::Rgb, true, 8, 3, 2).expect("a picture");
    picture.fill(0x4060_80ff);
    clipboard.set_image(&picture);
    let got = paste("", "");
    check("a picture is pasted once", &got.replace(" from us", ""), "- field:image/png");
    // WebKitGTK 2.54.1 gives it by itself, and at once.
    if got.contains("from us") {
        let away = "other.focus(); field.focus()";
        check("also when the field lost the keyboard and has it again", &paste(away, ""), "- field from us:image/png");
        check("but not in another field", &paste("other.focus()", ""), "-");
    }
    let pretend = "field.dispatchEvent(new ClipboardEvent(\"paste\"))";
    check("a page that pretends a paste gets no picture", &paste("", pretend), "- field from us:nothing");
    clipboard.set_text("text");
    check("text is pasted as before", &paste("", ""), "- field:text");
}

/// The page is drawn as large as the browser believes: the place of everything of ours comes from that.
/// `size`: the text size (percent) that the system has now, else the test changes it.
#[cfg(not(target_os = "macos"))]
fn text_size(window: &Window, view: &WebView, size: Option<u32>, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    let monitor = window.scale_factor();
    #[cfg(windows)]
    let ratio = || ask(view, "devicePixelRatio").parse::<f64>().unwrap_or_default();
    // WebKitGTK 2.50 draws the page larger and still says 1 there: its width tells the truth.
    #[cfg(target_os = "linux")]
    let ratio = || {
        use gtk::prelude::WidgetExt;
        use wry::WebViewExtUnix;
        let width = ask(view, "innerWidth").parse::<f64>().unwrap_or(f64::INFINITY);
        monitor * f64::from(view.webview().allocated_width()) / width
    };
    let mut compare = |name: &str, percent: u32| {
        let want = monitor * f64::from(percent) / 100.0;
        wait_for(Duration::from_secs(3), || (ratio() - want).abs() < 0.01);
        platform::read_scale(window, view);
        let (page, ours) = (ratio(), platform::scale_of(window));
        check(name, &format!("page {page:.2}, ours {ours:.2}"), &format!("page {want:.2}, ours {want:.2}"));
    };
    if let Some(size) = size {
        return compare(&format!("with the text size of the system at {size} %"), size);
    }
    compare("the usual text size", 100);
    set_text_size(view, monitor, 1.5);
    compare("larger text", 150);
    set_text_size(view, monitor, 1.0);
    compare("and back", 100);
}

/// Windows has no way to change it for one program: the view gets the scale that it leads to.
#[cfg(windows)]
fn set_text_size(view: &WebView, monitor: f64, size: f64) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller3;
    use windows::core::Interface;
    use wry::WebViewExtWindows;
    let controller: ICoreWebView2Controller3 = view.controller().cast().expect("a controller");
    // SAFETY: live COM controller on the UI thread.
    unsafe {
        // Else the engine goes back to the scale of the monitor.
        controller.SetShouldDetectMonitorScaleChanges(false).expect("a scale of our own");
        controller.SetRasterizationScale(monitor * size).expect("another scale");
    }
}

#[cfg(target_os = "linux")]
fn set_text_size(_: &WebView, _: f64, size: f64) {
    use gtk::prelude::ObjectExt;
    let settings = gtk::Settings::default().expect("the settings of GTK");
    settings.set_property("gtk-xft-dpi", (96.0 * 1024.0 * size) as i32);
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
    page.evaluate_script(page_scripts::LEAVE_FULL_SCREEN).expect("the page runs scripts");
    wait_for(Duration::from_secs(5), || told.borrow().len() > 1);
    check("and its end too", &format!("{:?}", told.borrow()), "[true, false]");
}

/// The open sidebar shows where a page leaves room for it: the page draws nothing there.
#[cfg(target_os = "linux")]
fn room_for_the_sidebar(page: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gtk::cairo::{Context, Format, ImageSurface};
    use gtk::prelude::*;
    use wry::WebViewExtUnix;

    let drawn = |left: u32| {
        platform::cut(page, platform::Cut { left, right: 0, width: 800, height: 600 });
        let mut picture = ImageSurface::create(Format::ARgb32, 800, 600).expect("a picture");
        page.webview().draw(&Context::new(&picture).expect("a pen"));
        picture.flush();
        let row = picture.stride() as usize * 300;
        let pixels = picture.data().expect("its pixels");
        [50, 600].map(|x| pixels[row + x * 4 + 3] > 0)
    };
    // With a graphics card, this page has its first picture when it changes, and only the window may take it.
    page.evaluate_script("document.body.style.background = 'white'").expect("the page runs scripts");
    wait_for(Duration::from_secs(1), || false);
    wait_for(Duration::from_secs(5), || drawn(0) == [true, true]);
    check("the page leaves room for the open sidebar", &format!("{:?}, {:?}", drawn(0), drawn(200)), "[true, true], [false, true]");
    drawn(0);
}

/// WebKitGTK before 2.54.2 draws the mirrored place of a part of the window with a graphics card on X11, so
/// each part has to reach from the top to the bottom.
#[cfg(target_os = "linux")]
fn whole_columns(check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gtk::prelude::*;

    let window = gtk::Window::new(gtk::WindowType::Popup);
    window.set_default_size(300, 200);
    window.show_all();
    let drawn = window.window().expect("a window of the system");
    wait_for(Duration::from_millis(500), || false);
    platform::in_whole_columns(&drawn);
    drawn.invalidate_rect(Some(&gtk::gdk::Rectangle::new(10, 20, 30, 40)), true);
    let part = drawn.update_area().filter(|area| area.num_rectangles() == 1).map(|area| area.rectangle(0));
    let part = part.map(|part| (part.x(), part.y(), part.width(), part.height()));
    check("a part of the window is drawn from top to bottom", &format!("{part:?}"), "Some((10, 0, 30, 200))");
    window.close();
}

/// The picture of a film whose own element fills the screen. Without a graphics card it was black, with the
/// controls over it.
#[cfg(target_os = "linux")]
fn picture_in_full_screen(page: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gtk::cairo::{Context, Format, ImageSurface};
    use gtk::prelude::*;
    use wry::WebViewExtUnix;

    const FILM: &str = "(function () {
        var canvas = document.createElement('canvas'), pen = canvas.getContext('2d');
        canvas.width = canvas.height = 64;
        setInterval(function () { pen.fillStyle = '#ff0000'; pen.fillRect(0, 0, 64, 64); }, 40);
        window.film = document.body.appendChild(document.createElement('video'));
        film.srcObject = canvas.captureStream(25);
        film.muted = true;
        film.play().catch(function (e) { document.title = e.name; });
    })()";
    page.evaluate_script(FILM).expect("the page runs scripts");
    wait_for(Duration::from_secs(5), || ask(page, "film.videoWidth") == "64");
    // The browser may have a style sheet of its own in the page: only what comes with the film counts.
    let around = "document.documentElement.children.length + ' ' + document.adoptedStyleSheets.length";
    let before = ask(page, around);
    page.evaluate_script("film.requestFullscreen()").expect("the page runs scripts");
    let mut middle = String::new();
    wait_for(Duration::from_secs(5), || {
        let mut picture = ImageSurface::create(Format::Rgb24, 800, 600).expect("a picture");
        page.webview().draw(&Context::new(&picture).expect("a pen"));
        picture.flush();
        let row = picture.stride() as usize * 300;
        middle = format!("{:?}", &picture.data().expect("its pixels")[row + 1600..row + 1603]);
        ask(page, "document.fullscreenElement === film") == "true" && middle == "[0, 0, 255]"
    });
    check("a film alone on the screen has its picture", &middle, "[0, 0, 255]");
    page.evaluate_script(page_scripts::LEAVE_FULL_SCREEN).expect("the page runs scripts");
    wait_for(Duration::from_secs(5), || ask(page, around) == before);
    check("and nothing of it stays in the page", &ask(page, around), &before);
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

/// A window that stayed on another virtual desktop is known as such. The keys of Windows make a desktop
/// here and remove it again.
#[cfg(windows)]
fn another_desktop(
    target: &tao::event_loop::EventLoopWindowTarget<Option<String>>,
    check: &mut dyn FnMut(&str, &str, &str) -> i32,
) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_D, VK_F4, VK_LCONTROL,
        VK_LWIN,
    };

    let window = WindowBuilder::new().with_inner_size(LogicalSize::new(300.0, 200.0)).build(target).expect("a window");
    let press = |key: VIRTUAL_KEY| {
        let event = |key, flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, dwFlags: flags, ..Default::default() } },
        };
        let keys = [VK_LCONTROL, VK_LWIN, key];
        let down = keys.map(|key| event(key, Default::default()));
        let up = keys.map(|key| event(key, KEYEVENTF_KEYUP));
        // SAFETY: whole structures of the size that is given.
        unsafe { SendInput(&[down, up].concat(), size_of::<INPUT>() as i32) };
    };
    let becomes = |here| {
        wait_for(Duration::from_secs(5), || platform::is_on_this_desktop(&window) == here);
        platform::is_on_this_desktop(&window).to_string()
    };
    check("a window is on the desktop it was opened on", &becomes(true), "true");
    press(VK_D);
    let away = becomes(false);
    check("and not on a new one", &away, "false");
    if away == "false" {
        press(VK_F4);
        check("it is there again when that one is gone", &becomes(true), "true");
    }
}

/// A page goes to another window, and the one that it was in closes: nothing of it is loaded again.
fn another_window(
    target: &tao::event_loop::EventLoopWindowTarget<Option<String>>,
    page_in: impl FnOnce(&Window, TabHooks) -> (WebViewHost, WebView),
    check: &mut dyn FnMut(&str, &str, &str) -> i32,
) {
    let open = || WindowBuilder::new().with_inner_size(LogicalSize::new(500.0, 400.0)).build(target).expect("a window");
    let (first, second) = (open(), open());
    let told = Told::default();
    let (_host, page) = page_in(&first, failure_hooks(Rc::clone(&told), |_| {}));
    let there = WebViewHost::new(&second);
    page.load_url(&app_page()).expect("an address");
    wait_for(Duration::from_secs(10), || ask(&page, "location.pathname + document.readyState") == "\"/onecomplete\"");
    page.evaluate_script(
        "document.body.innerHTML = '<textarea></textarea><p style=height:5000px>'; window.kept = 'kept'; \
         document.querySelector('textarea').value = 'typed'; history.pushState(null, '', '/two'); scrollTo(0, 700)",
    )
    .expect("the page runs scripts");
    let state = "[window.kept, document.querySelector('textarea').value, history.length > 1, Math.round(scrollY)].join(' ')";
    wait_for(Duration::from_secs(5), || ask(&page, state).contains("700"));
    let before = ask(&page, state);
    check("a page has something to lose", &before, "\"kept typed true 700\"");
    platform::left_window(&page, &first);
    there.take_in(&second, &page).expect("the other window takes the page");
    let bounds = wry::Rect {
        position: tao::dpi::LogicalPosition::new(0, 0).into(),
        size: LogicalSize::new(300, 200).into(),
    };
    page.set_bounds(bounds).expect("the page has a place there");
    drop(first);
    wait_for(Duration::from_secs(5), || ask(&page, "innerWidth + ' ' + innerHeight") == "\"300 200\"");
    check("in another window it has the size that it gets there", &ask(&page, "innerWidth + ' ' + innerHeight"), "\"300 200\"");
    check("and all that it had, also when the first one is gone", &ask(&page, state), &before);
    check("it can still go back", &page.can_go_back().unwrap_or(false).to_string(), "true");
    check("nothing of it failed on the way", &told.borrow().join(", "), "");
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

/// An extension runs in pages of websites and in none of ours, stops, and goes again. For a while the engine
/// took it, said that all went well, and had none: a switch of ours turned them all off.
#[cfg(windows)]
fn extensions(host: &WebViewHost, window: &Window, options: EngineOptions, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gunwale::platform::EngineSwitches;
    use gunwale::extensions::{Step, install};

    let (source, dir) = (tempfile::tempdir().expect("a folder"), tempfile::tempdir().expect("a folder"));
    for (name, text) in [
        (
            "manifest.json",
            r#"{ "manifest_version": 3, "name": "Test", "version": "1", "background": { "service_worker": "work.js" },
                "content_scripts": [{ "matches": ["http://127.0.0.1/*"], "js": ["page.js"] }] }"#,
        ),
        // Its part behind the pages ends after a while without work, so each page gives it some.
        ("page.js", "document.title = 'changed'; chrome.runtime.sendMessage('')"),
        ("work.js", "chrome.runtime.onMessage.addListener(function () {})"),
    ] {
        std::fs::write(source.path().join(name), text).expect("a file");
    }
    let engine = wry::webview_version().unwrap_or_default();
    let place = install::Place { dir: dir.path(), language: "en", engine: &engine };
    let ready = install::get(&install::Origin::Folder(source.path().into()), &place).expect("an extension");
    let (id, mark) = (ready.id, ready.version.mark);

    let profile = tempfile::tempdir().expect("a folder for the profile");
    let mut context = WebContext::new(Some(profile.path().to_path_buf()));
    let switches = EngineSwitches { extensions: true, ..options.switches };
    let mut view = |is_ours| {
        let builder = WebViewBuilder::new_with_web_context(&mut context).with_url(app_page());
        let options = EngineOptions { switches, is_ours, ..options };
        host.build(window, platform::configure_builder(builder, options)).expect("a view")
    };
    let (site, ours) = (view(false), view(true));
    let change = |step: Step| {
        let (tell, told) = std::sync::mpsc::channel();
        platform::change_extensions(&site, &step, dir.path(), move |ok| tell.send(ok).unwrap_or_default());
        soon(&told).flatten()
    };
    let runs = |view| {
        let (tell, told) = std::sync::mpsc::channel();
        platform::extensions_there(view, move |all| tell.send(all).unwrap_or_default());
        soon(&told).flatten().map(|all| all.get(&id).copied())
    };
    let title = || {
        let (tell, told) = std::sync::mpsc::channel();
        let page = app_page();
        let ask = format!("location.href === '{page}' && document.readyState === 'complete' ? document.title : ''");
        site.load_url(&page).expect("the page loads");
        let mut title = String::new();
        wait_for(Duration::from_secs(10), || {
            let tell = tell.clone();
            let _ = site.evaluate_script_with_callback(&ask, move |answer| tell.send(answer).unwrap_or_default());
            title = told.try_iter().last().unwrap_or(std::mem::take(&mut title));
            title.len() > 2
        });
        title
    };
    let after = |step: Step| format!("{:?} {:?} {}", change(step), runs(&site), title());
    let add = || Step::Add { id: id.clone(), mark: mark.clone() };
    let turn = |on| Step::Enable { id: id.clone(), on };
    check("an extension works in a page of a website", &after(add()), "Some(true) Some(Some(true)) \"changed\"");
    check("not while it is off", &after(turn(false)), "Some(true) Some(Some(false)) \"app\"");
    check("the same folder again changes nothing in that", &after(add()), "Some(true) Some(Some(false)) \"app\"");
    check("and it comes back", &after(turn(true)), "Some(true) Some(Some(true)) \"changed\"");
    check("our own pages have none", &format!("{:?}", runs(&ours)), "Some(None)");
    let known = |mb: Option<f32>| if mb.is_some_and(|mb| mb > 0.1) { "known".to_string() } else { format!("{mb:?}") };
    let memory = || {
        let (tell, told) = std::sync::mpsc::channel();
        platform::extensions_memory(&site, move |scripts, all| tell.send((scripts, all)).unwrap_or_default());
        let (scripts, all) = soon(&told).unwrap_or_default();
        format!("{} {}", known(scripts.get(&id).copied()), known(all))
    };
    let mut said = memory();
    for _ in 0..5 {
        if said != "known known" {
            title();
            said = memory();
        }
    }
    check("what it takes can be told", &said, "known known");
    check("one that was removed is gone", &after(Step::Remove { id: id.clone() }), "Some(true) Some(None) \"app\"");
}

/// The answer of the engine, when it comes.
#[cfg(windows)]
fn soon<T>(told: &std::sync::mpsc::Receiver<T>) -> Option<T> {
    let mut answer = None;
    wait_for(Duration::from_secs(20), || {
        answer = told.try_recv().ok();
        answer.is_some()
    });
    answer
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
    #[cfg(target_os = "macos")]
    let builder = builder
        .with_download_started_handler(|url, path| {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let hooks = downloads();
            let Some((id, dest)) = (hooks.start)(&url, &name) else { return false };
            platform::name_download(&url, id, dest.clone(), hooks.progress);
            *path = dest;
            true
        })
        .with_download_completed_handler(|_, path, whole| {
            (downloads().finish)(platform::ending_download().unwrap_or_default(), whole, path)
        });
    let page = host.build(window, platform::configure_builder(builder, options)).expect("the page of a tab");
    engine.attach_tab(&page, hooks, home(window));
    wait_for(Duration::from_secs(10), || told.try_recv().is_ok());
    page
}

/// Without compositing the engine has nothing to draw the animation of a page with, and its process ends:
/// YouTube crashed on a Raspberry Pi 4. To be without it as there, with a graphics card that GTK can't
/// use, run this with `GDK_GL=disable`.
#[cfg(target_os = "linux")]
fn view_transitions(page: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    let server = app_page();
    for (name, path, end) in [
        ("a page that animates a change of itself goes on", "/animated-state", "\"changed\""),
        ("and one that animates the way to the next page", "/animated-page", "\"arrived\""),
    ] {
        page.load_url(&server.replace("/one", path)).expect("the page loads");
        let mut title = String::new();
        wait_for(Duration::from_secs(8), || {
            title = ask(page, "document.title");
            title == end
        });
        check(name, &title, end);
    }
}

/// A page that nobody sees gives back what it doesn't need, and stays as it is. The engine itself waits
/// until the whole computer runs short: ten websites held 1.8 GB.
#[cfg(target_os = "linux")]
fn hidden_page(view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    let takes = || {
        let (tell, told) = std::sync::mpsc::channel();
        platform::tab_memory(view, false, Box::new(move |memory| tell.send(memory).expect("the test waits")));
        let mut mb = 0.0;
        wait_for(Duration::from_secs(10), || {
            mb = told.try_recv().ok().flatten().map_or(mb, |now| now.mb);
            mb > 0.0
        });
        mb
    };
    let fill = "window.kept = 'here'; (function () { var all = [];
        for (var i = 0; i < 1500000; i++) all.push({ n: i, text: 'old ' + i }); window.old = all; })(); window.old = null";
    view.evaluate_script(fill).expect("the page runs scripts");
    wait_for(Duration::from_secs(10), || ask(view, "window.old") == "null");
    let before = takes();
    platform::trim_page(view);
    let mut after = before;
    wait_for(Duration::from_secs(5), || {
        after = takes();
        after < before * 0.7
    });
    println!("engine: note - a page with old objects: {before:.1} MB, {after:.1} once it is asked");
    check("a page gives memory back when it is asked", &(after < before * 0.7).to_string(), "true");
    check("and stays as it is", &ask(view, "window.kept"), "\"here\"");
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
    // A page can take functions out of an empty frame that it has just made: `video_ads` has to be there first.
    let (tell, told) = std::sync::mpsc::channel();
    let frame = "(function () { var frame = document.body.appendChild(document.createElement('iframe'));
        return [typeof frame.contentWindow.document.later, frame.contentWindow.origin === origin].join(' '); })()";
    let _ = page.evaluate_script_with_callback(frame, move |answer| tell.send(answer).unwrap_or_default());
    let mut answer = String::new();
    wait_for(Duration::from_secs(5), || {
        answer = told.try_recv().unwrap_or(std::mem::take(&mut answer));
        !answer.is_empty()
    });
    check("and is in an empty frame before its page is", &answer, "\"string true\"");
}

/// Chromium pauses what a stopped page plays, and leaves it so: until 1.0-b8 a film was paused when the
/// person left it in a silent moment. Now the page is asked first.
fn plays_out_of_sight(view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    // A second of silence, as a file.
    const PLAY: &str = "(function () {
        var wav = 'RIFF\\x64\\x1f\\0\\0WAVEfmt \\x10\\0\\0\\0\\x01\\0\\x01\\0\\x40\\x1f\\0\\0\\x40\\x1f\\0\\0\\x01\\0\\x08\\0data\\x40\\x1f\\0\\0';
        window.sound = document.body.appendChild(document.createElement('audio'));
        sound.src = 'data:audio/wav;base64,' + btoa(wav + '\\x80'.repeat(8000));
        sound.loop = true;
        sound.play().catch(function (e) { document.title = e.name; });
    })()";
    let plays = |view: &WebView| page_scripts::plays(&ask(view, &page_scripts::plays_probe())).to_string();
    check("a page without a film may be stopped", &plays(view), "false");
    view.evaluate_script(PLAY).expect("the page runs scripts");
    wait_for(Duration::from_secs(5), || ask(view, "sound.readyState > 2 && !sound.paused") == "true");
    check("but not in a silent moment of one", &plays(view), "true");
    view.evaluate_script("sound.muted = true").expect("the page runs scripts");
    check("one that nobody hears may stop", &plays(view), "false");
    view.set_visible(false).expect("a view that can be hidden");
    platform::set_background(view, true, true);
    wait_for(Duration::from_secs(2), || false);
    platform::set_background(view, false, false);
    view.set_visible(true).expect("a view that can be shown");
    wait_for(Duration::from_secs(5), || ask(view, "sound.paused") == "false");
    check("and goes on when its page does", &ask(view, "sound.paused"), "false");
    view.evaluate_script("sound.remove(); sound.pause()").expect("the page runs scripts");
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

/// What a page asks comes to the program, with the address that the engine knows, and the page gets the
/// answer: no window of the engine or of the toolkit has a part in it.
fn questions(page_with: impl FnOnce(TabHooks) -> WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use std::io::{Read, Write};
    // As in `web+test`: a kind that no program opens. Windows only tells of kinds that one is there for.
    const KIND: &str = "gw-engine-test";
    #[cfg(windows)]
    let _known = test_program(KIND);

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    let address = format!("http://{}", listener.local_addr().expect("its address"));
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut request = [0; 4096];
                let read = stream.read(&mut request).unwrap_or_default();
                let request = String::from_utf8_lossy(&request[..read]).to_string();
                // `ana:secret`
                let locked = request.starts_with("GET /auth ") && !request.contains("Basic YW5hOnNlY3JldA==");
                let head = if locked { "401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"Router\"" } else { "200 OK" };
                let body = "<!doctype html><title>page</title>text";
                let _ = write!(
                    stream,
                    "HTTP/1.1 {head}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });

    let asked: Rc<RefCell<Vec<Question>>> = Rc::default();
    let mut hooks = failure_hooks(Told::default(), |_| {});
    let into = Rc::clone(&asked);
    hooks.signal = Rc::new(move |signal| {
        if let TabSignal::Asks(question) = signal {
            into.borrow_mut().push(question);
        }
    });
    let signal = Rc::clone(&hooks.signal);
    let view = page_with(hooks);
    platform::decide_navigation(&view, Rc::new(|_| true), signal);
    let settled = |path: &str| {
        let there = format!("location.pathname + document.readyState === '{path}complete'");
        wait_for(Duration::from_secs(10), || ask(&view, &there) == "true");
    };
    view.load_url(&address).expect("the engine loads it");
    settled("/");

    // What was asked, and what the page got for `reply`.
    let turn = |script: &str, reply: Reply| {
        asked.take();
        view.evaluate_script(&format!("window.said = '';setTimeout(function () {{ {script} }})")).expect("the page runs scripts");
        wait_for(Duration::from_secs(10), || !asked.borrow().is_empty());
        let Some(question) = asked.take().pop() else { return "nothing asked".to_string() };
        let from = if question.address.starts_with(&address) { "" } else { " from elsewhere" };
        settle(question.id, reply);
        let mut said = String::new();
        wait_for(Duration::from_secs(5), || {
            said = ask(&view, "window.said").trim_matches('"').to_string();
            !said.is_empty()
        });
        format!("{:?}{from}: {said}", question.ask)
    };
    // WKWebView writes `/` as `\/`.
    let path = || ask(&view, "location.pathname").replace("\\/", "/");
    let yes = |text: &str| Reply { yes: true, text: text.into(), ..Reply::default() };
    let no = Reply::default;

    check("a message of a page comes to the program", &turn("alert('Hi'); said = 'read'", yes("")), "Message(\"Hi\"): read");
    let confirm = "said = String(confirm('Sure?'))";
    check("a page that asks gets the yes", &turn(confirm, yes("")), "Confirm(\"Sure?\"): true");
    check("and the no", &turn(confirm, no()), "Confirm(\"Sure?\"): false");
    let prompt = "said = String(prompt('Name?', 'Ana'))";
    let shown = "Input { message: \"Name?\", text: \"Ana\" }";
    check("and what was written", &turn(prompt, yes("Z\u{e9}")), &format!("{shown}: Z\u{e9}"));
    check("or nothing at all", &turn(prompt, no()), &format!("{shown}: null"));

    // WKWebView has no location for sites, and the engine there asks before a page reads what was copied.
    if !cfg!(target_os = "macos") {
        let place = "navigator.geolocation.getCurrentPosition(function () { said = 'place' }, function (e) { said = 'code ' + e.code })";
        check("a site gets no location after a no", &turn(place, no()), "Rights([Location]): code 1");
    }
    camera(&view, turn, check);

    let outside = turn(&format!("location.href = '{KIND}:hello'; said = 'on'"), no());
    let want = format!("Outside {{ url: \"{KIND}:hello\", clicked: ");
    check("an address for another program is asked about", outside.get(..want.len()).unwrap_or(&outside), &want);
    check("and the page stays", &path(), "\"/\"");

    let leave = "addEventListener('beforeunload', function (e) { e.preventDefault(); e.returnValue = 'x' }); location.href = '/next'; said = 'x'";
    let stays = turn(leave, no());
    wait_for(Duration::from_secs(1), || false);
    check("a page with something unsaved asks before it goes", &format!("{stays}, {}", path()), "Leave: x, \"/\"");
    let goes = turn("location.href = '/next'", yes(""));
    settled("/next");
    check("and goes after a yes", &format!("{}, {}", goes.starts_with("Leave"), path()), "true, \"/next\"");

    view.load_url(&format!("{address}/auth")).expect("the engine loads it");
    let mut seen = Vec::new();
    for password in ["wrong", "secret"] {
        wait_for(Duration::from_secs(10), || !asked.borrow().is_empty());
        if let Some(question) = asked.take().pop() {
            seen.push(format!("{:?}", question.ask));
            settle(question.id, Reply { password: password.into(), ..yes("ana") });
        }
    }
    settled("/auth");
    let realm = "SignIn { realm: \"Router\" }";
    let end = format!("{}, {}", seen.join(", "), ask(&view, "document.title"));
    check("a server that wants a password asks until it is right", &end, &format!("{realm}, {realm}, \"page\""));
}

/// A program of this person that opens the addresses of `kind`: it does nothing.
#[cfg(windows)]
fn test_program(kind: &str) -> impl Drop + use<> {
    struct Gone(String);
    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::process::Command::new("reg").args(["delete", &self.0, "/f"]).output();
        }
    }
    let key = format!("HKCU\\Software\\Classes\\{kind}");
    for value in [vec!["/v", "URL Protocol", "/d", ""], vec![]] {
        let place = if value.is_empty() { format!("{key}\\shell\\open\\command") } else { key.clone() };
        let command = if value.is_empty() { vec!["/ve", "/d", "cmd /c exit"] } else { value };
        let _ = std::process::Command::new("reg").arg("add").arg(place).args(command).arg("/f").output();
    }
    Gone(key)
}

/// The engine has a camera that shows a test picture.
#[cfg(target_os = "linux")]
fn camera(view: &WebView, turn: impl Fn(&str, Reply) -> String, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use webkit2gtk::{SettingsExt, WebViewExt};
    use wry::WebViewExtUnix;
    let settings = view.webview().settings().expect("the settings of the view");
    settings.set_enable_media_stream(true);
    settings.set_enable_mock_capture_devices(true);
    check("a site gets no camera after a no", &turn(CAMERA, Reply::default()), "Rights([Camera]): NotAllowedError");
    let both = CAMERA.replace("video: true", "video: true, audio: true");
    let given = turn(&both, Reply { yes: true, ..Reply::default() });
    check("and camera and microphone after one yes", &given, "Rights([Camera, Microphone]): 2 live");
}

/// The camera of Windows is tried by hand, with `--use-fake-device-for-media-stream`.
#[cfg(windows)]
fn camera(_: &WebView, _: impl Fn(&str, Reply) -> String, _: &mut dyn FnMut(&str, &str, &str) -> i32) {}

#[cfg(target_os = "macos")]
fn camera(view: &WebView, turn: impl Fn(&str, Reply) -> String, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use objc2::{msg_send, sel};
    use wry::WebViewExtMacOS;
    // SAFETY: a property of the live view, and a setter of the engine for its own tests, if it is there.
    unsafe {
        let preferences = view.webview().configuration().preferences();
        let there: bool = msg_send![&preferences, respondsToSelector: sel!(_setMockCaptureDevicesEnabled:)];
        if !there {
            return println!("engine: note - no camera to try here");
        }
        let _: () = msg_send![&preferences, _setMockCaptureDevicesEnabled: true];
    }
    check("a site gets no camera after a no", &turn(CAMERA, Reply::default()), "Rights([Camera]): NotAllowedError");
    let given = turn(CAMERA, Reply { yes: true, ..Reply::default() });
    check("and the camera after a yes", &given, "Rights([Camera]): 1 live");
}

#[cfg(not(windows))]
const CAMERA: &str = "if (!navigator.mediaDevices) said = 'no devices';
  else navigator.mediaDevices.getUserMedia({ video: true }).then(function (stream) {
    said = stream.getTracks().filter(function (track) { return track.readyState === 'live' }).length + ' live';
  }, function (e) { said = e.name })";

/// How far a download of the engine is, also when the server falls silent in the middle: without a word of
/// the engine nobody can tell that nothing comes any more.
#[cfg(not(windows))]
fn files(engine: &Engine, page_with: impl FnOnce(TabHooks) -> WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    let address = format!("http://{}", listener.local_addr().expect("its address"));
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut asked = [0; 4096];
                let read = stream.read(&mut asked).unwrap_or_default();
                let silent = asked[..read].starts_with(b"GET /silent");
                let head = "HTTP/1.1 200 OK\r\nContent-Type: application/x-bittorrent\r\nContent-Length: 400000";
                let _ = write!(stream, "{head}\r\nConnection: close\r\n\r\n");
                let _ = stream.write_all(&vec![7; if silent { 40_000 } else { 400_000 }]);
                if silent {
                    let _ = stream.read(&mut asked);
                }
            });
        }
    });
    let folder = tempfile::tempdir().expect("a folder for files");
    FOLDER.set(folder.path().to_path_buf());
    let view = page_with(failure_hooks(Told::default(), |_| {}));
    let ended = || ENDED.with_borrow(|all| !all.is_empty());

    view.load_url(&format!("{address}/a.torrent")).expect("the engine loads it");
    wait_for(Duration::from_secs(15), || {
        platform::check_downloads(Instant::now());
        ended()
    });
    let size = std::fs::metadata(folder.path().join("a.torrent")).map_or(0, |file| file.len());
    let got = format!("{:?} {size} {}", FAR.take(), ENDED.take().len());
    check("a file comes whole, and the engine says so", &got, "(400000, Some(400000)) 400000 1");

    view.load_url(&format!("{address}/silent.torrent")).expect("the engine loads it");
    wait_for(Duration::from_secs(8), || {
        platform::check_downloads(Instant::now());
        FAR.get().1.is_some() && FAR.get().0 > 0
    });
    let (some, size) = FAR.take();
    let got = format!("{} of {size:?}, ended: {}", if some > 0 && some < 400_000 { "a part" } else { "nothing" }, ended());
    check("a server that falls silent leaves a part, and its size is known", &got, "a part of Some(400000), ended: false");
    engine.cancel_download(9);
    wait_for(Duration::from_secs(3), || std::fs::read_dir(folder.path()).is_ok_and(|files| files.count() == 1));
    let left = std::fs::read_dir(folder.path()).map_or(0, |files| files.count());
    check("cancelled, it leaves nothing", &left.to_string(), "1");
    FOLDER.take();
    ENDED.take();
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
    let taken = request.offer.is_some_and(|offer| platform::take_offer(offer, 7, &dest, false));
    check("the engine writes it", &taken.to_string(), "true");
    check("and the page stays for that long", &platform::has_downloads(&view).to_string(), "true");
    wait_for(Duration::from_secs(15), || {
        platform::check_downloads(Instant::now());
        ENDED.with_borrow(|all| !all.is_empty())
    });
    let ended = ENDED.take();
    check("a program ends", &format!("{ended:?}"), &format!("{:?}", [(7, Some(&dest))]));
    let same = std::fs::read(&dest).is_ok_and(|file| file == program);
    check("whole, with one request to the site", &same.to_string(), "true");
    check("and the page may go", &platform::has_downloads(&view).to_string(), "false");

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
    let [red, green, blue] = color_at(window, x);
    if green > 200 && red < 40 && blue < 40 { "page" } else { "no page" }
}

/// The colour of the window, 400 points from its top.
#[cfg(target_os = "linux")]
fn color_at(window: &Window, x: f64) -> [u8; 3] {
    let picture = picture_of(window);
    let pixel = &picture[picture.len() / 600 * 400 + x as usize * 4..][..3];
    [pixel[2], pixel[1], pixel[0]]
}

/// The 800 x 600 points of the window as GTK draws it.
#[cfg(target_os = "linux")]
fn picture_of(window: &Window) -> Vec<u8> {
    use gtk::prelude::WidgetExt;
    use tao::platform::unix::WindowExtUnix;
    let mut surface =
        gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 800, 600).expect("memory for a picture");
    {
        let canvas = gtk::cairo::Context::new(&surface).expect("a canvas");
        window.gtk_window().draw(&canvas);
    }
    surface.data().expect("nobody else has the picture").to_vec()
}

/// How many times the threads of the engine's processes for pages went back to sleep.
#[cfg(target_os = "linux")]
fn switches() -> u64 {
    let read = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap_or_default();
    let mut all = 0;
    for process in std::fs::read_dir("/proc").expect("/proc").flatten() {
        if !read(process.path().join("comm")).starts_with("WebKitWebProces") {
            continue;
        }
        for thread in std::fs::read_dir(process.path().join("task")).into_iter().flatten().flatten() {
            let status = read(thread.path().join("status"));
            let line = status.lines().find_map(|line| line.strip_prefix("voluntary_ctxt_switches:"));
            all += line.and_then(|count| count.trim().parse::<u64>().ok()).unwrap_or(0);
        }
    }
    all
}

/// The cursor of the bar was drawn twice a second for as long as the New Tab page was open.
#[cfg(target_os = "linux")]
fn steady_cursor(window: &Window, view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    let pictures = |rests: bool| {
        platform::rest_caret(rests);
        let field = "document.body.innerHTML = '<input style=\"width:300px\">'; document.querySelector('input').focus()";
        view.focus().and_then(|()| view.evaluate_script(field)).expect("the page takes the keyboard");
        wait_for(Duration::from_millis(400), || false);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..10 {
            seen.insert(picture_of(window));
            wait_for(Duration::from_millis(150), || false);
        }
        seen.len().to_string()
    };
    check("a text cursor blinks", &pictures(false), "2");
    check("the one of the bar is not drawn again", &pictures(true), "1");
    // Without a picture the engine could still look at it 60 times a second.
    let before = switches();
    wait_for(Duration::from_secs(2), || false);
    // A process that ended meanwhile takes its number with it.
    let looked = switches().saturating_sub(before);
    println!("engine: note - a cursor at rest: the pages worked {looked} times in 2 s");
    check("nor is it looked at", &(looked < 60).to_string(), "true");
    platform::rest_caret(false);
}

#[cfg(windows)]
fn color_at(window: &Window, x: f64) -> [u8; 3] {
    use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
    let (corner, scale) = (window.inner_position().unwrap_or_default(), window.scale_factor());
    // SAFETY: reads one point of the screen.
    let color = unsafe {
        let screen = GetDC(None);
        let color = GetPixel(screen, corner.x + (x * scale) as i32, corner.y + (400.0 * scale) as i32);
        ReleaseDC(None, screen);
        color.0
    };
    let [red, green, blue, _] = color.to_le_bytes();
    [red, green, blue]
}

#[cfg(target_os = "macos")]
fn color_at(window: &Window, x: f64) -> [u8; 3] {
    let corner = window.inner_position().unwrap_or_default().to_logical::<f64>(window.scale_factor());
    let folder = tempfile::tempdir().expect("a folder for the picture");
    let file = folder.path().join("point.bmp");
    let place = format!("{},{},2,2", corner.x + x, corner.y + 400.0);
    let _ = std::process::Command::new("/usr/sbin/screencapture").args(["-x", "-t", "bmp", "-R", &place]).arg(&file).status();
    let picture = std::fs::read(&file).unwrap_or_default();
    // Where the points begin is in the header.
    let start = picture.get(10..14).map_or(0, |at| u32::from_le_bytes([at[0], at[1], at[2], at[3]]) as usize);
    picture.get(start..start + 3).filter(|_| start > 0).map_or([1, 2, 3], |point| [point[2], point[1], point[0]])
}

/// Before the first website of a view is there, the view has the colour of the theme or lets through what is
/// behind: another colour flashed between two dark pages. A website that names no colour has to be white.
fn canvas(
    engine: &Engine,
    host: &WebViewHost,
    window: &Window,
    behind: &WebView,
    options: EngineOptions,
    check: &mut dyn FnMut(&str, &str, &str) -> i32,
) {
    // Green, so that a view that lets it through is known.
    behind.evaluate_script("document.body.style.background = '#0f0'").expect("the page runs scripts");
    let page = |options| {
        let (tell, told) = std::sync::mpsc::channel();
        let builder = WebViewBuilder::new()
            .with_bounds(wry::Rect {
                position: tao::dpi::LogicalPosition::new(0, 0).into(),
                size: LogicalSize::new(800, 600).into(),
            })
            .with_background_color(platform::before_website((90, 0, 0, 255)))
            .with_url(app_page().replace("/one", "/no-colour"))
            .with_on_page_load_handler(move |event, _| {
                if matches!(event, wry::PageLoadEvent::Finished) {
                    tell.send(()).unwrap_or_default();
                }
            });
        let page = host.build(window, platform::configure_builder(builder, options)).expect("the view of a website");
        // As in a tab: this once painted the view white again.
        engine.attach_tab(&page, failure_hooks(Told::default(), |_| {}), home(window));
        wait_for(Duration::from_millis(700), || false);
        (page, told)
    };
    let name = |color: [u8; 3]| match color {
        [60..=140, 0..=40, 0..=40] => "the theme".to_string(),
        [240..=255, 240..=255, 240..=255] => "white".to_string(),
        other => format!("{other:?}"),
    };
    let shown = |color| if cfg!(target_os = "linux") { name(color) } else { format!("{color:?}") };
    let want = if cfg!(target_os = "linux") { "the theme" } else { "[0, 255, 0]" };
    for (kind, dark_pages) in [("light", false), ("dark", true)] {
        let empty = page(EngineOptions { dark_pages, ..options });
        if cfg!(target_os = "linux") {
            // A slow computer hasn't drawn the view yet, and what is behind it is still there.
            wait_for(Duration::from_secs(5), || color_at(window, 600.0) != [0, 255, 0]);
        }
        check(&format!("a view for {kind} pages has no colour of its own yet"), &shown(color_at(window, 600.0)), want);
        drop(empty);
    }
    let (page, told) = page(options);
    wait_for(Duration::from_secs(10), || told.try_recv().is_ok());
    platform::website_canvas(&page).expect("the engine takes a colour");
    wait_for(Duration::from_millis(700), || false);
    check("a page that names no colour is white", &name(color_at(window, 600.0)), "white");
    behind.evaluate_script("document.body.style.background = ''").expect("the page runs scripts");
}

/// A light page turns dark and its photo doesn't, a dark one stays, and turning it off brings the page back
/// without a load.
fn dark_websites(
    host: &WebViewHost,
    window: &Window,
    options: EngineOptions,
    check: &mut dyn FnMut(&str, &str, &str) -> i32,
) {
    const PHOTO: &str = "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEUlEQVR4nGP4sEUDK2IYWhIAIWtzAf0LxIUAAAAASUVORK5CYII=";
    let folder = tempfile::tempdir().expect("a folder for pages");
    let sites = gunwale::dark_sites::DarkSites { on: true, except: Vec::new() };
    let page = |name: &str, style: &str| {
        let path = folder.path().join(name);
        let text = format!("<!doctype html><style>{style}</style><p>text</p><img src=\"data:image/png;base64,{PHOTO}\" style=\"position:fixed;left:500px;top:300px;width:250px;height:200px\">");
        std::fs::write(&path, text).expect("a page for the test");
        url::Url::from_file_path(path).expect("its address").to_string()
    };
    let open = |url: &str, dark: bool| {
        let mut builder = WebViewBuilder::new()
            .with_bounds(wry::Rect {
                position: tao::dpi::LogicalPosition::new(0, 0).into(),
                size: LogicalSize::new(800, 600).into(),
            })
            .with_url(url);
        if dark && !platform::DARKENS_BY_ITSELF {
            builder = builder.with_initialization_script(sites.script());
        }
        let view = host.build(window, platform::configure_builder(builder, options)).expect("the view of a page");
        if dark {
            platform::darken(&view, true);
        }
        view
    };
    // The page beside the photo, and the photo.
    let shown = || {
        let name = |[red, green, blue]: [u8; 3]| match (red, green, blue) {
            (220.., 150..210, ..90) => "photo".to_string(),
            (200.., 200.., 200..) => "light".to_string(),
            (..80, ..80, ..80) => "dark".to_string(),
            other => format!("{other:?}"),
        };
        format!("{}, {}", name(color_at(window, 200.0)), name(color_at(window, 600.0)))
    };
    let settles = |want: &str| {
        wait_for(Duration::from_secs(10), || shown() == want);
        // It stays so.
        wait_for(Duration::from_millis(700), || false);
        shown()
    };
    let light = page("light.html", "body{background:#fff;color:#222}");
    let view = open(&light, false);
    check("a light page is light", &settles("light, photo"), "light, photo");
    drop(view);
    let view = open(&light, true);
    check("a light page turns dark, and its photo keeps its colours", &settles("dark, photo"), "dark, photo");
    if !platform::DARKENS_BY_ITSELF {
        view.evaluate_script(&gunwale::dark_sites::DarkSites::default().change(false)).expect("the page runs scripts");
    }
    platform::darken(&view, false);
    check("it comes back without a load", &settles("light, photo"), "light, photo");
    platform::darken(&view, true);
    if !platform::DARKENS_BY_ITSELF {
        view.evaluate_script(&sites.change(false)).expect("the page runs scripts");
    }
    check("and turns dark without one", &settles("dark, photo"), "dark, photo");
    drop(view);
    for (what, style) in [
        ("with a dark background", "body{background:#181818;color:#ddd}"),
        ("that says so", ":root{color-scheme:dark;background:Canvas}"),
        ("with a white page under a dark one", "body{background:#fff}body::before{content:'';position:fixed;inset:0;z-index:-1}p{position:fixed;inset:0;margin:0;background:#101418;color:#eee}"),
    ] {
        let view = open(&page("dark.html", style), true);
        check(&format!("a page {what} stays dark"), &settles("dark, photo"), "dark, photo");
        drop(view);
    }
}

/// Files that the engine opens by itself: a text was white on white in the dark theme (WebKit), and one that
/// the engine can't show was copied to the downloads without a word.
fn own_files(
    engine: &Engine,
    host: &WebViewHost,
    window: &Window,
    options: EngineOptions,
    check: &mut dyn FnMut(&str, &str, &str) -> i32,
) {
    let folder = tempfile::tempdir().expect("a folder for files");
    let kept = tempfile::tempdir().expect("a folder for downloads");
    FOLDER.set(kept.path().to_path_buf());
    let address = |name: &str, bytes: &[u8]| {
        let path = folder.path().join(name);
        std::fs::write(&path, bytes).expect("a file for the test");
        url::Url::from_file_path(path).expect("its address").to_string()
    };
    let not_shown: Rc<RefCell<Vec<String>>> = Rc::default();
    let open = |url: &str| {
        let builder = WebViewBuilder::new()
            .with_bounds(wry::Rect {
                position: tao::dpi::LogicalPosition::new(0, 0).into(),
                size: LogicalSize::new(800, 600).into(),
            })
            .with_initialization_script_for_main_only(gunwale::webview::FILE_SCRIPT, true)
            .with_url(url);
        let options = EngineOptions { dark_pages: true, ..options };
        let page = host.build(window, platform::configure_builder(builder, options)).expect("the view of a file");
        let told = Rc::clone(&not_shown);
        let hooks = TabHooks {
            signal: Rc::new(move |signal| {
                if let TabSignal::NotShown { url, .. } = signal {
                    told.borrow_mut().push(url);
                }
            }),
            ..failure_hooks(Told::default(), |_| {})
        };
        engine.attach_tab(&page, hooks, home(window));
        page
    };
    let answer = |page: &WebView, script: &str| {
        let (tell, told) = std::sync::mpsc::channel();
        page.evaluate_script_with_callback(script, move |answer| drop(tell.send(answer))).expect("the page runs scripts");
        let mut answer = None;
        wait_for(Duration::from_secs(5), || {
            answer = told.try_recv().ok();
            answer.is_some()
        });
        answer.unwrap_or_default()
    };
    let page = open(&address("notes.txt", "ação — 1\n".as_bytes()));
    let look = "(function(){var s=getComputedStyle(document.documentElement),p=document.querySelector('pre');\
        return (p?p.textContent.trim():'')+' '+(s.color===s.backgroundColor||/, 0\\)$/.test(s.backgroundColor)?'unreadable':'readable')+\
        ' '+(p?getComputedStyle(p).whiteSpace:'')})()";
    let mut seen = String::new();
    wait_for(Duration::from_secs(8), || {
        seen = answer(&page, look);
        seen.contains("ação")
    });
    check("a text of this computer can be read in the dark theme", &seen, "\"ação — 1 readable pre-wrap\"");
    let kind = gunwale::page_scripts::page_file(&answer(&page, gunwale::page_scripts::FILE_PROBE));
    check("and is known as a text", &format!("{kind:?}"), "Text");
    drop(page);
    let page = open(&address("broken.png", b"\x89PNG\r\n\x1a\nno picture"));
    let mut kind = String::new();
    wait_for(Duration::from_secs(8), || {
        kind = format!("{:?}", gunwale::page_scripts::page_file(&answer(&page, gunwale::page_scripts::FILE_PROBE)));
        kind == "Damaged"
    });
    check("a broken picture is known", &kind, "Damaged");
    drop(page);
    // On macOS the answer comes from the handler of the downloads, which the browser adds itself.
    if !cfg!(target_os = "macos") {
        let archive = address("things.zip", b"PK\x03\x04 nothing in it");
        let page = open(&archive);
        wait_for(Duration::from_secs(8), || !not_shown.borrow().is_empty());
        wait_for(Duration::from_millis(500), || false);
        let copies = std::fs::read_dir(kept.path()).map_or(0, |files| files.count());
        let told = not_shown.borrow().first() == Some(&archive);
        check("a file that the engine can't show is told, and not copied", &format!("{told} {copies}"), "true 0");
        drop(page);
    }
    FOLDER.take();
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
const OPEN_WINDOW: &str = "open('about:blank', 'popup', 'width=300,height=200')";

/// It must not stay on the screen after the window of its page.
#[cfg(target_os = "linux")]
fn popup(engine: &Engine, window: &Window, _: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gtk::prelude::*;
    use wry::WebViewBuilderExtUnix;

    let windows = || gtk::Window::list_toplevels().iter().filter(|w| w.is_visible()).count();
    let before = windows();
    let opener = gtk::Window::new(gtk::WindowType::Toplevel);
    opener.set_default_size(800, 600);
    let page = WebViewBuilder::new().with_html(PAGE).build_gtk(&opener).expect("a web view");
    engine.attach_tab(&page, failure_hooks(Told::default(), |_| {}), home(window));
    opener.show_all();
    page.evaluate_script(OPEN_WINDOW).expect("the page runs scripts");
    wait_for(Duration::from_secs(10), || windows() == before + 2);
    check("a site opens a window of its own", &(windows() - before).to_string(), "2");
    // Without a size: a tab, but the site waits for the answer of a sign-in (nothing listens there).
    let open = |rest: &str| format!("open('http://127.0.0.1:9/{rest}'); 1");
    page.evaluate_script(&open("page")).expect("the page runs scripts");
    wait_for(Duration::from_secs(2), || windows() == before + 3);
    check("a page without a size gets no window", &(windows() - before).to_string(), "2");
    page.evaluate_script(&open("sign-in?client_id=1&redirect_uri=x")).expect("the page runs scripts");
    wait_for(Duration::from_secs(10), || windows() == before + 3);
    check("a sign-in without a size gets one", &(windows() - before).to_string(), "3");
    // As the browser does: the views first.
    drop(page);
    // SAFETY: nothing uses the window after this.
    unsafe { opener.destroy() };
    wait_for(Duration::from_secs(5), || windows() == before);
    check("and it closes with the window of its page", &(windows() - before).to_string(), "0");
}

/// What a script answers.
fn ask(page: &WebView, script: &str) -> String {
    let (tell, told) = std::sync::mpsc::channel();
    page.evaluate_script_with_callback(script, move |answer| drop(tell.send(answer))).expect("the page runs scripts");
    let mut answer = None;
    wait_for(Duration::from_secs(5), || {
        answer = told.try_recv().ok();
        answer.is_some()
    });
    answer.unwrap_or_default()
}

/// As the browser answers a page that opens a window with a size, in a tab and in such a window.
#[cfg(target_os = "macos")]
fn open_window(url: String, features: wry::NewWindowFeatures) -> NewWindowResponse {
    platform::open_popup(&url, &features, |builder| builder.with_new_window_req_handler(open_window))
}

/// A window to sign in talks with the page that opened it, says which site it is and closes when its page
/// does. Until 1.0-b8 it was a tab here, and the site waited for an answer that never came (#9).
#[cfg(target_os = "macos")]
fn popup(
    engine: &Engine,
    host: &WebViewHost,
    (window, chrome): (&Window, &WebView),
    options: EngineOptions,
    check: &mut dyn FnMut(&str, &str, &str) -> i32,
) {
    use objc2_app_kit::NSApplication;

    let main = objc2::MainThreadMarker::new().expect("the test runs on it");
    let titles = || {
        let windows = NSApplication::sharedApplication(main).windows();
        let shown = windows.iter().filter(|w| w.isVisible()).map(|w| w.title().to_string());
        shown.filter(|title| title.starts_with("http") || title == "about:blank").collect::<Vec<_>>().join(", ")
    };
    let site = app_page().replace("/one", "");
    let signs_in = site.replace("127.0.0.1", "localhost");
    let (tell, told) = std::sync::mpsc::channel();
    let builder = WebViewBuilder::new()
        .with_url(format!("{site}/opener"))
        .with_ipc_handler(|_| {})
        .with_initialization_script_for_main_only("window.ofTheTab = true", true)
        .with_on_page_load_handler(move |_, _| {
            let _ = tell.send(());
        })
        .with_new_window_req_handler(open_window);
    let builder = platform::configure_builder(platform::share_engine(builder, chrome), options);
    let page = host.build(window, builder).expect("the page of a tab");
    engine.attach_tab(&page, failure_hooks(Told::default(), |_| {}), home(window));
    wait_for(Duration::from_secs(10), || told.try_iter().count() > 1);
    let open = format!("window.signIn = open('{signs_in}/sign-in', 'popup', 'width=300,height=200')");
    page.evaluate_script(&open).expect("the page runs scripts");
    wait_for(Duration::from_secs(10), || titles().contains("Sign in"));
    check("a site opens a window of its own, with its name", &titles(), &format!("{signs_in} \u{2014} Sign in"));
    check("which talks with the page of the tab, and not as it", &ask(&page, "document.title"), "\"signed in localhost\"");
    // Its own window goes on with the session, tells it and closes.
    page.evaluate_script("signIn.postMessage('second step', '*')").expect("the page runs scripts");
    wait_for(Duration::from_secs(10), || titles().contains("Both steps"));
    check("and goes on in a second one", &titles(), &format!("{signs_in} \u{2014} Both steps"));
    page.evaluate_script("signIn.postMessage('', '*')").expect("the page runs scripts");
    wait_for(Duration::from_secs(5), || titles().is_empty());
    check("and closes when its page does", &format!("{}{}", titles(), ask(&page, "signIn.closed")), "true");
    page.load_url(&format!("{signs_in}/one")).expect("the page loads");
    wait_for(Duration::from_secs(10), || ask(&page, "document.title") == "\"app\"");
    // No engine promises an order for cookies of the same second.
    let cookies = ask(&page, "document.cookie.split('; ').sort().join('; ')");
    check("the tab is signed in then", &cookies, "\"session=yes; steps=2\"");
    page.load_url(&format!("{site}/pushy")).expect("the page loads");
    wait_for(Duration::from_secs(10), || ask(&page, "document.title") == "\"Pushy\"");
    wait_for(Duration::from_secs(1), || !titles().is_empty());
    check("a page that nobody clicked on opens none", &titles(), "");
    for address in ["https://web.whatsapp.com/", "https://accounts.google.com/", "https://www.youtube.com/", "https://www.netflix.com/login", "https://open.spotify.com/", "https://discord.com/login", "https://teams.microsoft.com/", "https://www.apple.com/"] {
        for shared in [false, true] {
            let mut builder = WebViewBuilder::new().with_url(address);
            if shared {
                builder = platform::share_engine(builder, chrome);
            }
            let site = host.build(window, platform::configure_builder(builder, options)).expect("a page");
            for seconds in [8, if address.contains("whatsapp") { 25 } else { 4 }] {
                wait_for(Duration::from_secs(seconds), || false);
                println!("probe: {address} with our part {shared}: {}", ask(&site, "[document.title, location.href.slice(0,80), 'canvas ' + document.querySelectorAll('canvas').length, 'worker ' + ('serviceWorker' in navigator), (document.body ? document.body.innerText : '').replace(/\\s+/g, ' ').slice(0, 260)].join(' | ')"));
            }
            drop(site);
        }
    }
    page.evaluate_script(&format!("window.empty = {OPEN_WINDOW}")).expect("the page runs scripts");
    wait_for(Duration::from_secs(5), || !titles().is_empty());
    check("an empty one says so", &titles(), "about:blank");
    // WhatsApp refused a browser without it (#144).
    println!("engine: note - sites hear {}, and {} without our part", ask(&page, "navigator.userAgent"), ask(chrome, "navigator.userAgent"));
    let hear = "[window, empty].map((w) => /\\) Version\\/\\d+\\.\\d+ Safari\\/605\\.1\\.15$/.test(w.navigator.userAgent)).join()";
    check("sites hear which Safari has this engine, also in a window of theirs", &ask(&page, hear), "\"true,true\"");
    // The one that its page closed may still be on the list for a moment.
    let closed = platform::close_popups(&page) > 0;
    wait_for(Duration::from_secs(5), || titles().is_empty());
    check("and it closes with the window of its page", &format!("{closed}{}", titles()), "true");
}

/// WebKit on macOS shows passkeys to every site and refuses each request in a program without Apple's
/// permission: the site waited for a window that never came. Where none works a site has to find none.
#[cfg(not(windows))]
fn passkeys(window: &Window, mut page: impl FnMut(&str) -> WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    const ASK: &str = "(async function () {
        var end = typeof PublicKeyCredential, key = { challenge: new Uint8Array(16), timeout: 3000 };
        if (window.PublicKeyCredential) end += ' ' + await PublicKeyCredential.isUserVerifyingPlatformAuthenticatorAvailable();
        if (!navigator.credentials) return end;
        var user = { id: key.challenge, name: 'me', displayName: 'me' };
        var made = Object.assign({ rp: { name: 'app' }, user: user, pubKeyCredParams: [{ type: 'public-key', alg: -7 }] }, key);
        for (var ask of [['get', { publicKey: key }], ['create', { publicKey: made }]])
            await navigator.credentials[ask[0]](ask[1]).then(
                function () { end += ', ' + ask[0] + ': yes' },
                function (e) { end += ', ' + ask[0] + ': ' + e.name + ' (' + e.message + ')' });
        return end;
    })().catch(function (e) { return 'failed: ' + e }).then(function (end) { window.said = end })";
    let mut says = |script| {
        let page = page(script);
        wait_for(Duration::from_secs(10), || ask(&page, "document.title") == "\"app\"");
        // A page without the keyboard is refused for that alone.
        window.set_focus();
        page.focus().unwrap_or_default();
        wait_for(Duration::from_secs(3), || ask(&page, "document.hasFocus()") == "true");
        page.evaluate_script(ASK).expect("the page runs scripts");
        let mut said = String::new();
        wait_for(Duration::from_secs(20), || {
            said = ask(&page, "window.said || ''");
            said.len() > 2
        });
        said
    };
    println!("engine: note - passkeys as the engine has them: {}", says(""));
    let refusal = "NotSupportedError (The operation is not supported.)";
    let none = if cfg!(target_os = "macos") { format!("\"undefined, get: {refusal}, create: {refusal}\"") } else { "\"undefined\"".into() };
    check("a site finds no passkey where none works", &says(platform::HIDE_PASSKEYS), &none);
}

/// What the page of the statistics says: the processes of the engine belong to the program, under whatever
/// name and parent the system lists them.
fn all_processes(view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    let now = consumption::sum(&platform::processes(platform::engine_process(view)));
    println!("engine: note - all processes: {now:?}");
    let has = |kind| now.parts.iter().any(|part| part.kind == kind && part.ram > 1.0);
    let seen = [Kind::Own, Kind::Pages, Kind::Services].map(has);
    check("the engine's processes are counted with ours", &format!("{seen:?}"), "[true, true, true]");
}

/// A shop named AVIF first and a JPEG after it in each `<img>`, and an engine without AVIF showed neither
/// (macOS 12, and WebKitGTK as Ubuntu builds it). One that reads it is left alone.
#[cfg(not(windows))]
fn pictures_without_avif(mut page: impl FnMut(&str) -> WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    const SHOW: &str = "(function () {
        var good = 'data:image/avif;base64,GOOD', bad = 'data:image/avif;base64,AAAA', gif = GIF;
        window.told = [0, 0, 0, 0];
        var img = function (i, names) { return '<img onerror=\"told[' + i + ']++\" ' + names + '>'; };
        document.body.innerHTML = img(0, 'srcset=\"' + good + ' 1x\" src=\"' + gif + '\"')
            + '<picture><source srcset=\"' + good + '\">' + img(1, 'src=\"' + gif + '\"') + '</picture>'
            + img(2, 'src=\"' + good + '\"')
            + img(3, 'srcset=\"' + bad + ' 1x, ' + gif + ' 0.5x\" src=\"' + bad + '\"');
        var test = new Image; test.onload = test.onerror = function (e) { window.reads = e.type; }; test.src = good;
    })()";
    let script = page_scripts::PICTURES_WITHOUT_AVIF;
    let pixel = script.split("image/avif;base64,").nth(1).and_then(|rest| rest.split('"').next()).expect("the pixel is in it");
    let mut shown = |script: &str, good: &str| {
        let page = page(script);
        wait_for(Duration::from_secs(10), || ask(&page, "document.title") == "\"app\"");
        page.evaluate_script(&SHOW.replace("GOOD", good).replace("GIF", &format!("{IMAGE:?}"))).expect("the page runs scripts");
        wait_for(Duration::from_secs(10), || ask(&page, "window.reads || ''").len() > 2);
        wait_for(Duration::from_secs(1), || false);
        let seen = "[...document.images].map((i, n) => (i.naturalWidth ? /gif|avif/.exec(i.currentSrc)[0] : 'none') + told[n]).join(' ')";
        (ask(&page, "window.reads") == "\"load\"", ask(&page, seen))
    };
    let next = "\"gif0 gif0 none1 gif0\"";
    let (reads, seen) = shown(script, pixel);
    println!("engine: note - this engine reads AVIF: {reads}");
    let right = if reads { "\"avif0 avif0 avif0 none1\"" } else { next };
    check("a picture that the engine can't read gives way to the next of its names", &seen, right);
    // An engine that reads AVIF stands in for one that doesn't: none of these pictures can be read.
    let (_, seen) = shown(&script.replace(pixel, "AAAA"), "AAAA");
    check("also in an engine that has never read one", &seen, next);
}

/// The tabs of a private window are one session, that no other window has. Each had one of its own until
/// 1.0-b8, and who signed in was a stranger in the next tab (#8).
#[cfg(target_os = "macos")]
fn private_session(
    host: &WebViewHost,
    window: &Window,
    options: EngineOptions,
    check: &mut dyn FnMut(&str, &str, &str) -> i32,
) {
    use wry::WebViewExtMacOS;

    let site = app_page();
    let page = |is_private, chrome: Option<&WebView>| {
        let (tell, told) = std::sync::mpsc::channel();
        let mut builder = WebViewBuilder::new().with_url(&site).with_on_page_load_handler(move |event, _| {
            if matches!(event, wry::PageLoadEvent::Finished) {
                let _ = tell.send(());
            }
        });
        if let Some(chrome) = chrome {
            builder = platform::share_engine(builder, chrome);
        }
        let options = EngineOptions { is_private, ..options };
        let page = host.build(window, platform::configure_builder(builder, options)).expect("the page of a tab");
        wait_for(Duration::from_secs(10), || told.try_recv().is_ok());
        page
    };
    let knows = |page: &WebView| ask(page, "document.cookie + ' ' + localStorage.who");
    let bar = page(true, None);
    let first = page(true, Some(&bar));
    first.evaluate_script("document.cookie = 'who=me'; localStorage.who = 'me'").expect("the page runs scripts");
    wait_for(Duration::from_millis(500), || false);
    let second = page(true, Some(&bar));
    check("the tabs of a private window are one session", &knows(&second), "\"who=me me\"");
    let other = page(true, None);
    let seen = [knows(&page(true, Some(&other))), knows(&page(false, None))].join(", ");
    check("that no other window has", &seen, "\" undefined\", \" undefined\"");
    // SAFETY: live views, on the main thread.
    let kept = [&first, &second].map(|page| unsafe { page.webview().configuration().websiteDataStore().isPersistent() });
    check("and that is only in memory", &format!("{kept:?}"), "[false, false]");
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

/// The wheel turned over something that doesn't scroll reaches the box of all views, and GTK drew its glow
/// along the edges of the window (#38).
#[cfg(target_os = "linux")]
fn wheel_at_the_edge(view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
    use gtk::cairo::{Context, Format, ImageSurface};
    use gtk::gdk::ffi;
    use gtk::glib::translate::ToGlibPtr;
    use gtk::prelude::*;
    use wry::WebViewExtUnix;

    let views = view.webview();
    let bin = views.ancestor(gtk::ScrolledWindow::static_type()).expect("the box of the views");
    let picture = || {
        let mut picture = ImageSurface::create(Format::ARgb32, bin.allocated_width(), 40).expect("a picture");
        bin.draw(&Context::new(&picture).expect("a pen"));
        picture.flush();
        picture.data().expect("its pixels").to_vec()
    };
    let surface = bin.window().expect("it is on screen");
    let pointer = surface.display().default_seat().and_then(|seat| seat.pointer()).expect("a pointer");
    // The pages of the test are above it, and would draw something of their own.
    let hidden: Vec<_> = views.parent().and_downcast::<gtk::Container>().map(|c| c.children()).unwrap_or_default();
    hidden.iter().for_each(|view| view.set_opacity(0.0));
    let before = picture();
    for _ in 0..20 {
        // SAFETY: as in `keyboard`.
        unsafe {
            let event = ffi::gdk_event_new(ffi::GDK_SCROLL);
            let fields = &mut *event.cast::<ffi::GdkEventScroll>();
            fields.window = surface.to_glib_full();
            (fields.direction, fields.delta_y) = (ffi::GDK_SCROLL_SMOOTH, -1.0);
            ffi::gdk_event_set_device(event, pointer.to_glib_none().0);
            gtk::ffi::gtk_widget_event(bin.to_glib_none().0, event);
            ffi::gdk_event_free(event);
        }
    }
    let after = picture();
    hidden.iter().for_each(|view| view.set_opacity(1.0));
    check("the wheel draws no glow at the edges of the window", &format!("{}", before == after), "true");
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
fn popup(_: &Engine, _: &Window, view: &WebView, check: &mut dyn FnMut(&str, &str, &str) -> i32) {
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
