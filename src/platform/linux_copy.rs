//! The clipboard. WebKitGTK copies images only from its own menu, which the browser replaces,
//! and tells an app nothing but the address of the image: get it again the way the page did.

use std::time::Duration;

use gtk::{gdk, gdk_pixbuf, gio, glib};
use image::RgbaImage;
use webkit2gtk::{CookieManagerExt, SettingsExt, WebContextExt, WebViewExt};
use wry::{WebView, WebViewExtUnix};

/// Largest image file downloaded for a copy.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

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

/// Empty the clipboard if it still holds `text`.
pub fn clear_copied_text(_window: &tao::window::Window, text: &str) {
    let text = text.to_string();
    clipboard().request_text(move |clipboard, current| {
        if current == Some(text.as_str()) {
            clipboard.set_text("");
        }
    });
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

async fn find_image(view: &webkit2gtk::WebView, url: &str, page: &str) -> Option<RgbaImage> {
    let file = if url.starts_with("http") {
        let cookies = cookies_for(view, url).await;
        let referer = crate::privacy::referrer_for_navigation(page, url, true);
        let agent = WebViewExt::settings(view).and_then(|s| s.user_agent()).map(String::from).unwrap_or_default();
        let url = url.to_string();
        gio::spawn_blocking(move || fetch(&url, &agent, referer.as_deref(), &cookies)).await.ok().flatten()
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

/// The content type and the bytes of the image file.
fn fetch(url: &str, agent: &str, referer: Option<&str>, cookies: &str) -> Option<(String, Vec<u8>)> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let http: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent(agent)
        .build()
        .into();
    let mut request = http.get(url).header("Accept", "image/png,image/webp,image/*;q=0.8,*/*;q=0.5");
    if let Some(referer) = referer {
        request = request.header("Referer", referer);
    }
    if !cookies.is_empty() {
        request = request.header("Cookie", cookies);
    }
    let mut answer = request.call().map_err(|e| tracing::debug!("image to copy: {e}")).ok()?;
    let mime = answer.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let bytes = answer.body_mut().with_config().limit(MAX_BYTES).read_to_vec().ok()?;
    Some((mime, bytes))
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
        let (mime, bytes) = fetch(&url, "Agent/1", Some("https://a.example/"), "sid=1; b=2").unwrap();
        assert_eq!((mime.as_str(), &bytes), ("image/png", &png));
        assert_eq!(decode(&bytes).map(|i| i.dimensions()), Some((3, 2)));
        let request = request.join().unwrap();
        for header in ["cookie: sid=1; b=2", "referer: https://a.example/", "user-agent: agent/1"] {
            assert!(request.contains(header), "{header} in {request}");
        }
        assert!(decode(b"<svg/>").is_none());
    }
}
