//! What the extensions of the person need from a window: the panel under the button of one, and a view
//! that belongs to the websites when no website is open.

use std::sync::Arc;

use super::*;

/// Many panels close themselves and open a tab right after it: the page lives a little longer.
const PANEL_ENDS_AFTER: Duration = Duration::from_millis(1500);
/// As in other browsers, in logical pixels.
const PANEL_SIZES: (f64, f64, f64) = (25.0, 800.0, 600.0);

/// Tells the panel how large its page is. The view starts at the smallest size, so what the page can't
/// do without is what shows. Our word for "close" is Escape, unless the page uses that key itself.
const PANEL_SCRIPT: &str = r#"(function () {
  if (self !== top) return;
  // Taken before the page runs: one that puts its own object in `window.chrome` takes the bridge of
  // the engine with it (Keeper does), and `window.ipc` only reaches for it when it is called.
  var bridge = window.chrome && window.chrome.webview;
  var post = bridge ? bridge.postMessage.bind(bridge) : window.ipc.postMessage.bind(window.ipc), last = "";
  function tell() {
    var page = document.documentElement, body = document.body;
    if (!body) return;
    var end = body.getBoundingClientRect().bottom + parseFloat(getComputedStyle(body).marginBottom || 0);
    var height = page.scrollHeight > innerHeight ? page.scrollHeight : Math.min(innerHeight, end);
    var size = Math.ceil(page.scrollWidth) + "x" + Math.ceil(height);
    if (size !== last) post(last = size);
  }
  addEventListener("DOMContentLoaded", function () {
    var watch = new ResizeObserver(tell);
    watch.observe(document.documentElement);
    watch.observe(document.body);
    new MutationObserver(function () { requestAnimationFrame(tell); }).observe(document.body, { childList: true, subtree: true, attributes: true });
    tell();
  });
  addEventListener("load", tell);
  addEventListener("keydown", function (e) {
    if (e.isTrusted && e.key === "Escape" && !e.defaultPrevented) post("close");
  });
})();"#;

/// What the panel of an extension tells.
#[derive(Debug, Clone, PartialEq)]
pub enum PanelNews {
    /// Its page is there.
    Loaded,
    /// The page is this large, in logical pixels.
    Size(f64, f64),
    /// The page or the person closed it, or (`false`) the keyboard went elsewhere.
    Over(bool),
    /// It asks for a new tab with this address.
    Opens(String),
    /// The page in the side panel closed itself.
    SideOver,
}

/// The page of an extension at the side of the pages. It exists while it is open.
pub(super) struct Docked {
    id: String,
    pub(super) view: WebView,
    pub(super) bounds: Cell<Rect>,
    pub(super) cut: Cell<platform::Cut>,
    pub(super) shown: Cell<bool>,
}

pub(super) struct Panel {
    id: String,
    view: WebView,
    bounds: Cell<Rect>,
    shown: bool,
    closed: Option<Instant>,
}

/// A view that shows nothing. Whoever still needs it holds the other end.
pub(super) type Helper = (Arc<()>, WebView);

fn size_of(text: &str) -> Option<PanelNews> {
    let (width, height) = text.split_once('x')?;
    let side = |text: &str, limit: f64| Some(f64::from(text.parse::<u16>().ok()?).clamp(PANEL_SIZES.0, limit));
    Some(PanelNews::Size(side(width, PANEL_SIZES.1)?, side(height, PANEL_SIZES.2)?))
}

impl Views {
    /// Views of websites and of extensions share a profile that ours are not in.
    fn site_options(&self) -> EngineOptions {
        EngineOptions {
            switches: self.switches,
            is_chrome: false,
            is_ours: false,
            is_private: self.is_private,
            dark_pages: self.dark_pages,
            remember_forms: self.remember_forms,
            block_third_party_cookies: false,
            block_webgl: false,
            webrtc_ip_protection: false,
            site_databases: false,
        }
    }

    /// Open the page `url` of the extension `id` out of sight: it shows once it has said how large it is.
    pub fn open_panel(&mut self, id: &str, url: &str, script: String) -> Result<(), ViewError> {
        self.panel = None;
        let window = self.window_id;
        let tell = |proxy: &EventLoopProxy<UserEvent>| {
            let proxy = proxy.clone();
            move |news| {
                let _ = proxy.send_event(UserEvent::ExtensionPanel { window, news });
            }
        };
        let (size, loaded, opens, over) = (tell(&self.proxy), tell(&self.proxy), tell(&self.proxy), tell(&self.proxy));
        let owner = id.to_string();
        let smallest = (PANEL_SIZES.0 * platform::scale_of(&self.window)).round() as u32;
        let bounds = Rect { position: PhysicalPosition::new(0, 0).into(), size: PhysicalSize::new(smallest, smallest).into() };
        let context = Rc::clone(&self.context);
        let mut context = context.borrow_mut();
        let builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_url(url)
            .with_bounds(bounds)
            .with_visible(false)
            .with_focused(false)
            .with_background_color((255, 255, 255, 255))
            .with_devtools(true)
            .with_clipboard(true)
            .with_initialization_script_for_main_only(script, true)
            .with_initialization_script_for_main_only(PANEL_SCRIPT, true)
            .with_ipc_handler(move |request| match request.body().as_str() {
                "close" => size(PanelNews::Over(true)),
                text => size_of(text).into_iter().for_each(&size),
            })
            .with_on_page_load_handler(move |event, _| {
                if matches!(event, PageLoadEvent::Finished) {
                    loaded(PanelNews::Loaded);
                }
            })
            .with_navigation_handler(move |url| id_of_address(&url) == Some(&owner))
            .with_new_window_req_handler(move |url, _| {
                opens(PanelNews::Opens(url));
                NewWindowResponse::Deny
            });
        let builder = platform::share_engine(builder, &self.chrome);
        let builder = platform::configure_builder(builder, self.site_options());
        let view = self.host.build(&self.window, builder)?;
        platform::watch_keys(&view, tell_window(&self.proxy, self.window_id));
        platform::watch_panel(&view, Rc::new(move |by_page| over(PanelNews::Over(by_page))));
        // Drawn, or the page would not say its size, but nobody sees it there.
        self.stack(&[], None);
        platform::place_under(&view, self.tabs.values().find(|t| t.shown.get()).map_or(&self.chrome, |t| &t.view));
        view.set_visible(true)?;
        self.panel = Some(Panel { id: id.to_string(), view, bounds: Cell::new(bounds), shown: false, closed: None });
        Ok(())
    }

    /// The extension whose panel is open.
    pub fn panel(&self) -> Option<&str> {
        self.panel.as_ref().filter(|panel| panel.closed.is_none()).map(|panel| panel.id.as_str())
    }

    /// Put the panel where it belongs, over everything else. It gets the keyboard the first time.
    pub fn place_panel(&mut self, rect: LogicalRect) {
        let scale = platform::scale_of(&self.window);
        let Some(panel) = self.panel.as_mut().filter(|panel| panel.closed.is_none()) else { return };
        place(&panel.view, &panel.bounds, physical(rect, scale));
        if !std::mem::replace(&mut panel.shown, true) {
            platform::raise(&panel.view);
            platform::focus_view(&panel.view);
        }
    }

    /// Open the side panel with the page `url` of the extension `id`. [`relayout`](Self::relayout) shows it.
    pub fn open_docked(&mut self, id: &str, url: &str, script: String) -> Result<(), ViewError> {
        self.docked = None;
        let window = self.window_id;
        let tell = |proxy: &EventLoopProxy<UserEvent>| {
            let proxy = proxy.clone();
            move |news| {
                let _ = proxy.send_event(UserEvent::ExtensionPanel { window, news });
            }
        };
        let (opens, over) = (tell(&self.proxy), tell(&self.proxy));
        let owner = id.to_string();
        let bounds = Rect { position: PhysicalPosition::new(0, 0).into(), size: PhysicalSize::new(1, 1).into() };
        let context = Rc::clone(&self.context);
        let mut context = context.borrow_mut();
        let builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_url(url)
            .with_bounds(bounds)
            .with_visible(false)
            .with_focused(false)
            .with_background_color((255, 255, 255, 255))
            .with_devtools(true)
            .with_clipboard(true)
            .with_initialization_script_for_main_only(script, true)
            .with_navigation_handler(move |url| id_of_address(&url) == Some(&owner))
            .with_new_window_req_handler(move |url, _| {
                opens(PanelNews::Opens(url));
                NewWindowResponse::Deny
            });
        let builder = platform::share_engine(builder, &self.chrome);
        let builder = platform::configure_builder(builder, self.site_options());
        let view = self.host.build(&self.window, builder)?;
        platform::watch_keys(&view, tell_window(&self.proxy, self.window_id));
        // Only its own wish closes it: it stays while the keyboard is elsewhere.
        let by_itself = move |by_page| {
            if by_page {
                over(PanelNews::SideOver);
            }
        };
        platform::watch_panel(&view, Rc::new(by_itself));
        let (cut, shown) = (Cell::default(), Cell::new(false));
        self.docked = Some(Docked { id: id.to_string(), view, bounds: Cell::new(bounds), cut, shown });
        Ok(())
    }

    /// The extension whose side panel is open.
    pub fn docked(&self) -> Option<&str> {
        self.docked.as_ref().map(|docked| docked.id.as_str())
    }

    /// Returns whether it was open. Its view ends, and with it what it took.
    pub fn close_docked(&mut self) -> bool {
        let was_open = self.docked.take().is_some();
        if was_open {
            self.tidy_at = Some(Instant::now() + TIDY_AFTER_CLOSE);
        }
        was_open
    }

    pub(super) fn place_docked(&self, layout: Layout) {
        let Some(docked) = &self.docked else { return };
        let show = layout.docked_width() > 0;
        if show {
            place(&docked.view, &docked.bounds, docked_rect(&self.window, layout));
            self.cut_view(&docked.view, docked.bounds.get(), &docked.cut);
        }
        if docked.shown.get() != show && docked.view.set_visible(show).is_ok() {
            docked.shown.set(show);
        }
        self.raise_docked();
    }

    /// It is over the top bar, which fills the window then.
    pub(super) fn raise_docked(&self) {
        if let Some(view) = self.docked_shown() {
            platform::raise(view);
        }
    }

    pub(super) fn docked_shown(&self) -> Option<&WebView> {
        self.docked.as_ref().filter(|docked| docked.shown.get()).map(|docked| &docked.view)
    }

    /// The window is active again.
    pub fn focus_panel(&self) {
        if let Some(panel) = self.panel.iter().find(|panel| panel.closed.is_none()) {
            platform::focus_view(&panel.view);
        }
    }

    /// Run a script in the panel, as if the person had asked its page for it.
    pub fn eval_panel(&self, js: &str) {
        if let Some(panel) = &self.panel
            && let Err(e) = panel.view.evaluate_script(js)
        {
            tracing::warn!("a script failed in the panel of an extension: {e}");
        }
    }

    /// Returns whether it was open.
    pub fn close_panel(&mut self) -> bool {
        let Some(panel) = self.panel.as_mut().filter(|panel| panel.closed.is_none()) else { return false };
        panel.closed = Some(Instant::now());
        let _ = panel.view.set_visible(false);
        true
    }

    /// Let go of the panel that closed and of the helper that nobody needs. Returns when to ask again.
    pub fn end_extension_views(&mut self, now: Instant) -> Option<Instant> {
        self.helper.take_if(|(needed, _)| Arc::strong_count(needed) == 1);
        let end = self.panel.as_ref()?.closed? + PANEL_ENDS_AFTER;
        if now < end {
            return Some(end);
        }
        self.panel = None;
        self.tidy_at = Some(now + TIDY_AFTER_CLOSE);
        None
    }

    /// A view with the profile of the websites, for a question about it.
    pub fn site_view(&self) -> Option<&WebView> {
        if !self.switches.extensions {
            return Some(&self.chrome);
        }
        let tab = self.tabs.values().find(|t| t.kind != ViewKind::Internal).map(|t| &t.view);
        let docked = self.docked.as_ref().map(|docked| &docked.view);
        tab.or(self.panel.as_ref().map(|panel| &panel.view)).or(docked).or(self.helper.as_ref().map(|(_, view)| view))
    }

    /// As [`site_view`](Self::site_view), for work that must not end with a tab: the view stays for as
    /// long as somebody holds the other value.
    pub fn lasting_site_view(&mut self) -> Result<(Arc<()>, &WebView), ViewError> {
        if !self.switches.extensions {
            return Ok((Arc::default(), &self.chrome));
        }
        let helper = if let Some(helper) = self.helper.take() {
            helper
        } else {
            let context = Rc::clone(&self.context);
            let mut context = context.borrow_mut();
            let builder = WebViewBuilder::new_with_web_context(&mut context)
                .with_url("about:blank")
                .with_visible(false)
                .with_focused(false)
                .with_navigation_handler(|url| url == "about:blank")
                .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
            let builder = platform::share_engine(builder, &self.chrome);
            let builder = platform::configure_builder(builder, self.site_options());
            (Arc::default(), self.host.build(&self.window, builder)?)
        };
        let (needed, view) = self.helper.insert(helper);
        Ok((Arc::clone(needed), view))
    }

    /// One view of each profile that is in use: what counts for a whole profile is told to these.
    pub(super) fn one_of_each_profile(&self) -> impl Iterator<Item = &WebView> {
        [&self.chrome].into_iter().chain(self.site_view().filter(|_| self.switches.extensions))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_keeps_the_way_to_the_browser_from_before_the_page() {
        let taken = PANEL_SCRIPT.find("window.chrome.webview").expect("the bridge of the engine");
        assert!(taken < PANEL_SCRIPT.find("addEventListener").expect("the first listener"));
    }

    #[test]
    fn a_page_says_how_large_its_panel_is() {
        let size = |text| match size_of(text) {
            Some(PanelNews::Size(width, height)) => Some((width, height)),
            _ => None,
        };
        assert_eq!(size("360x420"), Some((360.0, 420.0)));
        assert_eq!((size("1x0"), size("5000x65535")), (Some((25.0, 25.0)), Some((800.0, 600.0))));
        for text in ["", "x", "1", "-1x5", "1e9x5", "99999x5", "NaNx1", "1x2x3", "close"] {
            assert_eq!(size(text), None, "{text}");
        }
    }
}
