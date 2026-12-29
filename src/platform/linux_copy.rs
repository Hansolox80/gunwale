//! The clipboard. WebKitGTK copies images only from its own menu, which the browser replaces,
//! and tells an app nothing but the address of the image: get it again the way the page did.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::glib::object::ObjectExt;
use gtk::prelude::WidgetExt;
use gtk::{gdk, gdk_pixbuf, gio, glib};
use image::RgbaImage;
use url::Url;
use webkit2gtk::{
    CookieManagerExt, LoadEvent, SettingsExt, UserContentInjectedFrames, UserContentManagerExt, UserScript,
    UserScriptInjectionTime, WebContextExt, WebViewExt,
};
use wry::{WebView, WebViewExtUnix};

use crate::outside;

/// Largest image file downloaded for a copy.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Largest clipboard image injected on paste (keeps base64 memory bounded).
const MAX_PASTE_BYTES: usize = 20 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

const PASTE_WORLD: &str = "paste-image";

const PASTE_SCRIPT: &str = r#"
    const resolveTarget = () => {
      let doc = document;
      const docs = [doc];
      let target = doc.activeElement;
      while (target) {
        if (target.shadowRoot && target.shadowRoot.activeElement) {
          target = target.shadowRoot.activeElement;
        } else if (target.tagName === "IFRAME") {
          try {
            doc = target.contentDocument;
          } catch (_) {
            return null;
          }
          if (!doc) return null;
          docs.push(doc);
          target = doc.activeElement || doc;
        } else {
          break;
        }
      }
      return { doc, docs, target: target || doc };
    };
    const pastes = (globalThis.__gunwalePastes ||= new Map());
    if (mode === "capture") {
      const found = resolveTarget();
      if (!found) return false;
      const listeners = [];
      const listen = (node, type, fn, capture = false) => {
        if (!node) return;
        node.addEventListener(type, fn, capture);
        listeners.push([node, type, fn, capture]);
      };
      const cancel = () => {
        const entry = pastes.get(id);
        if (!entry) return;
        pastes.delete(id);
        entry.cleanup();
      };
      const checkFocus = () => {
        const cur = resolveTarget();
        if (!cur || cur.doc !== found.doc || cur.target !== found.target) {
          cancel();
        }
      };
      if (found.target !== found.doc) listen(found.target, "blur", cancel);
      for (const d of found.docs) {
        listen(d.defaultView, "blur", cancel);
        listen(d, "focus", checkFocus, true);
      }
      found.cleanup = () => {
        for (const [node, type, fn, capture] of listeners) {
          node.removeEventListener(type, fn, capture);
        }
      };
      pastes.set(id, found);
      return true;
    }
    const pending = pastes.get(id);
    pastes.delete(id);
    if (pending) pending.cleanup();
    if (mode === "clear" || !pending) return false;
    const cur = resolveTarget();
    if (!cur || cur.doc !== pending.doc || cur.target !== pending.target || !pending.target.isConnected) {
      return false;
    }
    const raw = atob(data);
    const bytes = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
    const file = new File([bytes], name, { type: mime });
    const dt = new DataTransfer();
    dt.items.add(file);
    const ev = new ClipboardEvent("paste", {
      bubbles: true,
      cancelable: true,
      composed: true,
      clipboardData: dt,
    });
    pending.target.dispatchEvent(ev);
    return true;
"#;

/// Let the engine draw an image our decoders don't know (SVG, AVIF) or only the page can reach
/// (`blob:`). Runs out of reach of the page's own scripts.
const DRAW_IMAGE: &str = r#"
    const image = new Image();
    image.src = src;
    await image.decode();
    const canvas = document.createElement("canvas");
    canvas.width = image.naturalWidth || 300;
    canvas.height = image.naturalHeight || 150;
    canvas.getContext("2d").drawImage(image, 0, 0, canvas.width, canvas.height);
    return canvas.toDataURL("image/png");
"#;

/// The program that has the clipboard answers at once, unless it hangs.
const ANSWERS_WITHIN: Duration = Duration::from_millis(300);

fn clipboard() -> gtk::Clipboard {
    gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD)
}

pub fn copy_text(_window: &tao::window::Window, text: &str) -> bool {
    clipboard().set_text(text);
    true
}

/// As [`copy_text`], but a clipboard manager that knows the mark of the password managers (Klipper,
/// CopyQ) doesn't keep it.
pub fn copy_secret(_window: &tao::window::Window, text: &str) -> bool {
    const MARK: &str = "x-kde-passwordManagerHint";
    let texts = ["UTF8_STRING", "text/plain;charset=utf-8", "TEXT", "STRING", "text/plain"];
    let same = gtk::TargetFlags::empty();
    let targets: Vec<_> = texts.into_iter().map(|name| gtk::TargetEntry::new(name, same, 0)).collect();
    let targets = [targets, vec![gtk::TargetEntry::new(MARK, same, 1)]].concat();
    let text = text.to_string();
    clipboard().set_with_data(&targets, move |_, wanted, which| {
        if which == 1 {
            wanted.set(&gdk::Atom::intern(MARK), 8, b"secret");
        } else {
            wanted.set_text(&text);
        }
    })
}

/// Empty the clipboard if it still holds `text`. Another program can have it by now, as clipboard managers
/// do, and its answer needs the GTK loop. `ending`: no loop comes any more, so wait for it here.
pub fn clear_copied_text(_window: &tao::window::Window, text: &str, ending: bool) {
    let text = text.to_string();
    let answered = Rc::new(Cell::new(false));
    let answer = Rc::clone(&answered);
    clipboard().request_text(move |clipboard, current| {
        if current == Some(text.as_str()) {
            clipboard.set_text("");
            if let Some(display) = clipboard.display() {
                display.sync();
            }
        }
        answer.set(true);
    });
    let (events, limit) = (glib::MainContext::default(), Instant::now() + ANSWERS_WITHIN);
    while ending && !answered.get() && Instant::now() < limit {
        if !events.iteration(false) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Copy the image at `url`, shown by the page at `page`. The clipboard changes when it is ready.
pub fn copy_image(view: &WebView, url: &str, page: &str) {
    let (view, url, page) = (view.webview(), url.to_string(), page.to_string());
    glib::MainContext::default().spawn_local(async move {
        let pixels = match find_image(&view, &url, &page).await {
            Some(image) => to_pixbuf(image),
            None => None,
        };
        match pixels {
            Some(pixels) => clipboard().set_image(&pixels),
            None => tracing::warn!("could not copy the image"),
        }
    });
}

/// The engine's own menu never opens.
pub fn close_page_menu() {}

// ponytail: WebKitGTK bug #325114 is fixed in 2.54.1; remove this shim (and the rare distro-backport double-paste risk
// on Ctrl+V) once older versions are unsupported.
fn webkit_drops_clipboard_images(major: u32, minor: u32, micro: u32) -> bool {
    (major, minor, micro) < (2, 54, 1)
}

pub fn webkit_needs_image_paste_fix() -> bool {
    // SAFETY: pure version getters with no preconditions.
    unsafe {
        webkit_drops_clipboard_images(
            webkit2gtk::ffi::webkit_get_major_version(),
            webkit2gtk::ffi::webkit_get_minor_version(),
            webkit2gtk::ffi::webkit_get_micro_version(),
        )
    }
}

fn is_web_uri(uri: &str) -> bool {
    uri.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || uri.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://"))
}

pub fn wants_image_paste(view: &webkit2gtk::WebView) -> bool {
    webkit_needs_image_paste_fix() && view.uri().is_some_and(|u| is_web_uri(&u))
}

type DocGenEntry = (glib::WeakRef<webkit2gtk::WebView>, Rc<Cell<u64>>, Rc<Cell<u64>>);
type ViewState = (Rc<Cell<u64>>, u64, Rc<Cell<u64>>, u64);

thread_local! {
    static DOC_GENS: std::cell::RefCell<Vec<DocGenEntry>> = const { std::cell::RefCell::new(Vec::new()) };
    static NEXT_PASTE_ID: Cell<u64> = const { Cell::new(1) };
    static CLIPBOARD_GEN: std::cell::RefCell<Option<Rc<Cell<u64>>>> = const { std::cell::RefCell::new(None) };
}

fn clipboard_generation() -> (Rc<Cell<u64>>, u64) {
    CLIPBOARD_GEN.with_borrow_mut(|slot| {
        let counter = slot.get_or_insert_with(|| {
            let counter = Rc::new(Cell::new(0u64));
            let bumped = Rc::clone(&counter);
            clipboard().connect_owner_change(move |_, _| {
                bumped.set(bumped.get().wrapping_add(1));
            });
            counter
        });
        (Rc::clone(counter), counter.get())
    })
}

fn next_paste_id() -> u64 {
    NEXT_PASTE_ID.with(|cell| {
        let id = cell.get();
        cell.set(id.wrapping_add(1));
        id
    })
}

/// Track main-frame load generations so pending async image pastes cancel after navigation or reload.
/// Registers an empty script in `PASTE_WORLD` so WebKit keeps that isolated world alive across calls.
pub fn track_document(view: &webkit2gtk::WebView) {
    if let Some(ucm) = view.user_content_manager() {
        let script = UserScript::for_world(
            "",
            UserContentInjectedFrames::TopFrame,
            UserScriptInjectionTime::Start,
            PASTE_WORLD,
            &[],
            &[],
        );
        ucm.add_script(&script);
    }
    let generation = Rc::new(Cell::new(0u64));
    let bumped = Rc::clone(&generation);
    view.connect_load_changed(move |_, event| {
        if matches!(event, LoadEvent::Started | LoadEvent::Committed) {
            bumped.set(bumped.get().wrapping_add(1));
        }
    });
    let focus_gen = Rc::new(Cell::new(0u64));
    let focus_bumped = Rc::clone(&focus_gen);
    view.connect_focus_out_event(move |_, _| {
        focus_bumped.set(focus_bumped.get().wrapping_add(1));
        glib::Propagation::Proceed
    });
    let weak = view.downgrade();
    DOC_GENS.with_borrow_mut(|docs| {
        docs.retain(|(w, _, _)| w.upgrade().is_some());
        docs.push((weak, generation, focus_gen));
    });
}

fn doc_generation(view: &webkit2gtk::WebView) -> Option<ViewState> {
    DOC_GENS.with_borrow_mut(|docs| {
        docs.retain(|(w, _, _)| w.upgrade().is_some());
        docs.iter()
            .find(|(w, _, _)| w.upgrade().as_ref() == Some(view))
            .map(|(_, generation, focus)| (Rc::clone(generation), generation.get(), Rc::clone(focus), focus.get()))
    })
}

fn choose_image_target(targets: &[&str]) -> Option<(&'static str, &'static str)> {
    let has_text_or_uri = targets.iter().any(|t| {
        let mime = t.split(';').next().unwrap_or(t).trim();
        mime.eq_ignore_ascii_case("utf8_string")
            || mime.eq_ignore_ascii_case("text")
            || mime.eq_ignore_ascii_case("string")
            || mime.eq_ignore_ascii_case("text/uri-list")
            || mime.eq_ignore_ascii_case("text/plain")
            || mime.eq_ignore_ascii_case("text/html")
    });
    if has_text_or_uri {
        return None;
    }
    const CANDIDATES: [(&str, &str); 4] = [
        ("image/png", "image.png"),
        ("image/jpeg", "image.jpg"),
        ("image/webp", "image.webp"),
        ("image/gif", "image.gif"),
    ];
    CANDIDATES
        .into_iter()
        .find(|(mime, _)| targets.iter().any(|t| t.eq_ignore_ascii_case(mime)))
}

fn paste_arguments(mode: &str, id: u64, data: &str, mime: &str, name: &str) -> glib::Variant {
    let named = glib::VariantDict::new(None);
    named.insert("mode", mode);
    named.insert("id", id.to_string());
    named.insert("data", data);
    named.insert("mime", mime);
    named.insert("name", name);
    named.end()
}

/// Inject an image from the clipboard as a page `paste` event on WebKitGTK < 2.54.1.
/// Captures the focused recipient in an isolated world first and cancels if focus,
/// document generation, or clipboard owner changes before delivery.
/// When `fallback_to_native` is set, delegates non-image pastes back to `Paste`.
/// Returns `false` if this view has no tracked document generation yet.
pub fn paste_image(view: &webkit2gtk::WebView, fallback_to_native: bool) -> bool {
    let Some((doc_gen, expected_doc, focus_gen, expected_focus)) = doc_generation(view) else {
        return false;
    };
    let (clip_gen, expected_clip) = clipboard_generation();
    let paste_id = next_paste_id();
    let weak = view.downgrade();
    let clear = {
        let doc_gen = Rc::clone(&doc_gen);
        let weak = weak.clone();
        move || {
            if doc_gen.get() == expected_doc
                && let Some(wv) = weak.upgrade()
            {
                let args = paste_arguments("clear", paste_id, "", "", "");
                wv.call_async_javascript_function(
                    PASTE_SCRIPT,
                    Some(&args),
                    Some(PASTE_WORLD),
                    None,
                    gio::Cancellable::NONE,
                    |_| {},
                );
            }
        }
    };
    let wv = view.clone();
    glib::MainContext::default().spawn_local(async move {
        let capture = paste_arguments("capture", paste_id, "", "", "");
        let captured = wv
            .call_async_javascript_function_future(PASTE_SCRIPT, Some(&capture), Some(PASTE_WORLD), None)
            .await
            .is_ok_and(|v| v.to_string() == "true");
        if doc_gen.get() != expected_doc || clip_gen.get() != expected_clip || focus_gen.get() != expected_focus {
            clear();
            return;
        }
        if !captured {
            clear();
            if fallback_to_native {
                wv.execute_editing_command("Paste");
            }
            return;
        }
        clipboard().request_contents(&gdk::Atom::intern("TARGETS"), move |clipboard, selection| {
            if doc_gen.get() != expected_doc || clip_gen.get() != expected_clip || focus_gen.get() != expected_focus {
                clear();
                return;
            }
            let names: Vec<String> = selection
                .targets()
                .unwrap_or_default()
                .into_iter()
                .map(|a| a.name().to_string())
                .collect();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let Some((mime, name)) = choose_image_target(&refs) else {
                clear();
                if fallback_to_native && let Some(wv) = weak.upgrade() {
                    wv.execute_editing_command("Paste");
                }
                return;
            };
            let doc_gen_inner = Rc::clone(&doc_gen);
            let clip_gen_inner = Rc::clone(&clip_gen);
            let focus_gen_inner = Rc::clone(&focus_gen);
            let weak_inner = weak.clone();
            clipboard.request_contents(&gdk::Atom::intern(mime), move |_, data| {
                if doc_gen_inner.get() != expected_doc
                    || clip_gen_inner.get() != expected_clip
                    || focus_gen_inner.get() != expected_focus
                {
                    clear();
                    return;
                }
                let Some(wv) = weak_inner.upgrade() else { return };
                let len = data.length();
                if !usize::try_from(len).is_ok_and(|n| n > 0 && n <= MAX_PASTE_BYTES) {
                    clear();
                    tracing::debug!("image paste skipped: {len} bytes (limit {MAX_PASTE_BYTES})");
                    if fallback_to_native {
                        wv.execute_editing_command("Paste");
                    }
                    return;
                }
                let encoded = glib::base64_encode(&data.data());
                glib::MainContext::default().spawn_local(async move {
                    if doc_gen_inner.get() != expected_doc
                        || clip_gen_inner.get() != expected_clip
                        || focus_gen_inner.get() != expected_focus
                    {
                        clear();
                        return;
                    }
                    let args = paste_arguments("paste", paste_id, &encoded, mime, name);
                    if let Err(e) = wv
                        .call_async_javascript_function_future(PASTE_SCRIPT, Some(&args), Some(PASTE_WORLD), None)
                        .await
                    {
                        clear();
                        tracing::debug!("image paste: {e}");
                    }
                });
            });
        });
    });
    true
}

async fn find_image(view: &webkit2gtk::WebView, url: &str, page: &str) -> Option<RgbaImage> {
    let file = if url.starts_with("http") {
        let cookies = cookies_for(view, url).await;
        let agent = WebViewExt::settings(view).and_then(|s| s.user_agent()).map(String::from).unwrap_or_default();
        let (url, page) = (url.to_string(), page.to_string());
        gio::spawn_blocking(move || fetch(&url, &agent, &page, &cookies)).await.ok().flatten()
    } else {
        crate::favicons::decode_data_url(url)
    };
    let Some((mime, bytes)) = file else { return draw(view, url).await };
    let (image, bytes) = gio::spawn_blocking(move || (decode(&bytes), bytes)).await.ok()?;
    if image.is_some() {
        return image;
    }
    let mime = mime.split(';').next().unwrap_or_default().to_string();
    draw(view, &format!("data:{mime};base64,{}", glib::base64_encode(&bytes))).await
}

async fn cookies_for(view: &webkit2gtk::WebView, url: &str) -> String {
    let Some(manager) = view.context().and_then(|c| c.cookie_manager()) else { return String::new() };
    let cookies = manager.cookies_future(url).await.unwrap_or_default();
    let pairs = cookies.into_iter().filter_map(|mut c| Some(format!("{}={}", c.name()?, c.value()?)));
    pairs.collect::<Vec<_>>().join("; ")
}

/// The content type and the bytes of the image file. Redirects are followed here, one by one: the cookies
/// are only for the site that they came from, and the local network is only for its own pages.
fn fetch(url: &str, agent: &str, page: &str, cookies: &str) -> Option<(String, Vec<u8>)> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent(agent)
        .max_redirects(0)
        .build();
    let http = outside::Guard::new(page).agent(config);
    let first = Url::parse(url).ok()?;
    let mut url = first.clone();
    for _ in 0..=MAX_REDIRECTS {
        let mut request = http.get(url.as_str()).header("Accept", "image/png,image/webp,image/*;q=0.8,*/*;q=0.5");
        if let Some(referer) = crate::privacy::referrer_for_navigation(page, url.as_str(), true) {
            request = request.header("Referer", referer);
        }
        if !cookies.is_empty() && url.origin() == first.origin() {
            request = request.header("Cookie", cookies);
        }
        let mut answer = request.call().map_err(|e| tracing::debug!("image to copy: {e}")).ok()?;
        let header = |name| answer.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        if answer.status().is_redirection() {
            url = outside::redirect(&url, &header("location"))?;
            continue;
        }
        let mime = header("content-type");
        let bytes = answer.body_mut().with_config().limit(MAX_BYTES).read_to_vec().ok()?;
        return Some((mime, bytes));
    }
    None
}

fn decode(bytes: &[u8]) -> Option<RgbaImage> {
    image::load_from_memory(bytes).ok().map(image::DynamicImage::into_rgba8)
}

/// The named arguments of [`DRAW_IMAGE`].
fn arguments(src: &str) -> glib::Variant {
    let named = glib::VariantDict::new(None);
    named.insert("src", src);
    named.end()
}

async fn draw(view: &webkit2gtk::WebView, src: &str) -> Option<RgbaImage> {
    let drawn = view
        .call_async_javascript_function_future(DRAW_IMAGE, Some(&arguments(src)), Some("copy-image"), None)
        .await
        .map_err(|e| tracing::debug!("image to copy: {e}"))
        .ok()?;
    let (_, png) = crate::favicons::decode_data_url(&drawn.to_string())?;
    decode(&png)
}

fn to_pixbuf(image: RgbaImage) -> Option<gdk_pixbuf::Pixbuf> {
    let (width, height) = (i32::try_from(image.width()).ok()?, i32::try_from(image.height()).ok()?);
    let pixels = glib::Bytes::from_owned(image.into_raw());
    let row = width.checked_mul(4)?;
    Some(gdk_pixbuf::Pixbuf::from_bytes(&pixels, gdk_pixbuf::Colorspace::Rgb, true, 8, width, height, row))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn script_arguments_have_the_type_webkit_wants() {
        assert_eq!(arguments("blob:x").type_().as_str(), "a{sv}");
    }

    #[test]
    fn image_paste_selection_and_arguments() {
        assert!(webkit_drops_clipboard_images(2, 52, 6));
        assert!(webkit_drops_clipboard_images(2, 54, 0));
        assert!(!webkit_drops_clipboard_images(2, 54, 1));
        assert!(is_web_uri("https://gemini.google.com/app"));
        assert!(is_web_uri("http://localhost:8000"));
        assert!(!is_web_uri("gunwale://settings"));
        assert!(!is_web_uri("é"));
        assert_eq!(choose_image_target(&["image/png"]), Some(("image/png", "image.png")));
        assert_eq!(choose_image_target(&["text/html", "image/png"]), None);
        assert_eq!(choose_image_target(&["text/html;charset=utf-8", "image/png"]), None);
        assert_eq!(choose_image_target(&["TEXT/HTML; charset=UTF-8", "image/png"]), None);
        assert_eq!(choose_image_target(&["image/webp", "image/jpeg"]), Some(("image/jpeg", "image.jpg")));
        assert_eq!(choose_image_target(&["UTF8_STRING", "image/png"]), None);
        assert_eq!(choose_image_target(&["text/plain;charset=utf-8", "image/png"]), None);
        assert_eq!(choose_image_target(&["text/uri-list", "image/png"]), None);
        assert_eq!(choose_image_target(&[]), None);
        assert!(PASTE_SCRIPT.contains("composed: true"));
        assert!(PASTE_SCRIPT.contains("if (!doc) return null;"));
        assert!(PASTE_SCRIPT.contains("cur.target !== pending.target"));
        assert!(PASTE_SCRIPT.contains("globalThis.__gunwalePastes ||= new Map()"));
        assert!(PASTE_SCRIPT.contains("pastes.set(id, found)"));
        assert!(PASTE_SCRIPT.contains("pastes.get(id)"));
        assert!(PASTE_SCRIPT.contains("pastes.delete(id)"));
        assert!(PASTE_SCRIPT.contains("mode === \"clear\""));
        assert!(PASTE_SCRIPT.contains("listen(found.target, \"blur\", cancel)"));
        assert!(PASTE_SCRIPT.contains("listen(d.defaultView, \"blur\", cancel)"));
        assert!(PASTE_SCRIPT.contains("listen(d, \"focus\", checkFocus, true)"));
        assert!(PASTE_SCRIPT.contains("pending.cleanup()"));
        assert_eq!(paste_arguments("paste", 1, "AA==", "image/png", "image.png").type_().as_str(), "a{sv}");
    }

    #[test]
    fn the_image_is_requested_like_the_page_did() {
        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(3, 2, image::Rgba([9, 8, 7, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let png = png.into_inner();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/pic", server.local_addr().unwrap());
        let body = png.clone();
        let request = std::thread::spawn(move || {
            let (mut client, _) = server.accept().unwrap();
            let mut buffer = [0; 4096];
            let read = client.read(&mut buffer).unwrap();
            write!(client, "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
            client.write_all(&body).unwrap();
            String::from_utf8_lossy(&buffer[..read]).to_lowercase()
        });
        assert!(fetch(&url, "Agent/1", "https://203.0.113.1/", "sid=1").is_none(), "a site of the Internet");
        let page = url.replace("/pic", "/page");
        let (mime, bytes) = fetch(&url, "Agent/1", &page, "sid=1; b=2").unwrap();
        assert_eq!((mime.as_str(), &bytes), ("image/png", &png));
        assert_eq!(decode(&bytes).map(|i| i.dimensions()), Some((3, 2)));
        let request = request.join().unwrap();
        for header in ["cookie: sid=1; b=2", &format!("referer: {page}"), "user-agent: agent/1"] {
            assert!(request.contains(header), "{header} in {request}");
        }
        assert!(decode(b"<svg/>").is_none());
    }
}
