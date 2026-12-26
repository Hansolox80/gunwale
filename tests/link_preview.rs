//! The address of a link as the corner of the page shows it: the script runs in WebKit's own
//! JavaScript engine.
#![cfg(target_os = "linux")]

use javascriptcore::{Context, ContextExt, ExceptionExt};

fn eval(code: &str) -> String {
    let context = Context::new();
    let mut answer = String::new();
    for (name, code) in [("script", include_str!("../ui/shared/link_preview.js")), ("test", code)] {
        answer = context.evaluate_with_source_uri(code, name, 1).map(|a| a.to_string()).unwrap_or_default();
        if let Some(e) = context.exception() {
            panic!("{name}: {}", e.report().unwrap_or_default());
        }
    }
    answer
}

fn shown(href: &str, columns: usize) -> String {
    eval(&format!("mbLinkText({href:?}, {columns})"))
}

#[test]
fn the_host_is_always_whole() {
    let long = "https://example.com/one/two/three/four/report-of-the-year.html?utm=1&x=2";
    assert_eq!(shown(long, 80), long);
    assert_eq!(shown(long, 60), "https://example.com/one/two/three/…/report-of-the-year.html…");
    assert_eq!(shown(long, 46), "https://example.com/…/report-of-the-year.html…");
    assert_eq!(shown(long, 24), "https://example.com/o…ml");
    assert_eq!(shown("https://example.com/", 60), "https://example.com");
    // Its end says whose it is, and a label is never cut.
    let server = "https://a-very-long-name-of-a-server.somewhere.in.the.cloud.xn--mnchen-3ya.example/x";
    assert_eq!(shown(server, 40), "https://….cloud.xn--mnchen-3ya.example");
}

#[test]
fn nobody_hides_where_a_link_goes() {
    assert_eq!(shown("https://user:secret@example.com/private", 60), "https://example.com/private");
    assert_eq!(shown("https://bank.example%2F@evil.example/login", 60), "https://evil.example/login");
    // Text that turns the rest around, or that nobody sees, stays escaped.
    assert_eq!(shown("https://a.example/%E2%80%AEfdp.exe%E2%80%8B", 60), "https://a.example/%E2%80%AEfdp.exe%E2%80%8B");
    assert_eq!(shown("https://a.example/%2F%3F%20", 60), "https://a.example/%2F%3F%20");
    assert!(shown(&format!("data:text/html,{}", "a".repeat(9_000)), 30).chars().count() <= 30);
}

#[test]
fn letters_are_never_cut_in_half() {
    assert_eq!(shown("https://pt.wikipedia.org/wiki/S%C3%A3o_Paulo", 60), "https://pt.wikipedia.org/wiki/São_Paulo");
    assert_eq!(shown("https://a.example/%zz%C3%28", 60), "https://a.example/%zz%C3%28");
    // Escaped and plain letters, accents of their own, pictures of two halves, wide letters.
    let checked = eval(
        r#"
        var seed = 7, bad = "", n = 0;
        function rnd(n) { return (seed = (seed * 1103515245 + 12345) % 2147483648) % n; }
        var bits = ["a", "xyz", "%C3%A9", "%F0%9F%9A%A2", "e%CC%81", "%20", "%2F", "%E6%9D%B1", "-", ".", "/", "/", "%E2%80%8D", "%ff"];
        for (var i = 0; i < 5000 && !bad; i++) {
          var path = "";
          for (var k = rnd(30); k > 0; k--) path += bits[rnd(bits.length)];
          var max = 21 + rnd(80), text = mbLinkText("https://site.example/" + path + (rnd(2) ? "?q=" + path : ""), max);
          if (text.indexOf("https://site.example") !== 0 || text.length > max * 2 || /%(?![0-9a-f]{2})/i.test(text) ||
              /[\ud800-\udbff](?![\udc00-\udfff])|(?:^|[^\ud800-\udbff])[\udc00-\udfff]/.test(text) ||
              /\u2026\p{M}/u.test(text) || /[\u200b-\u200f\u202a-\u202e]/.test(text)) bad = path + " " + max + " " + text;
          n++;
        }
        bad || String(n)"#,
    );
    assert_eq!(checked, "5000");
}
