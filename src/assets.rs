//! Embedded UI files. `build.rs` minifies and deflates every page, style sheet,
//! script and locale; they are inflated when an engine asks for them and freed
//! once served, so the binary carries about a third of their size and the
//! process keeps no copy.

use std::borrow::Cow;

/// A UTF-8 file as written by `build.rs`: its length (`u32`, little-endian)
/// followed by raw deflate data.
#[derive(Clone, Copy)]
pub struct Packed(pub &'static [u8]);

/// Embed the packed form of a file under `ui/`.
#[macro_export]
macro_rules! packed {
    ($path:literal) => {
        $crate::assets::Packed(include_bytes!(concat!(env!("OUT_DIR"), "/min/", $path, ".z")))
    };
}

impl Packed {
    /// The original text. Empty (and logged) if the embedded data is damaged.
    pub fn text(self) -> Cow<'static, str> {
        match self.unpack() {
            Some(text) => Cow::Owned(text),
            None => {
                tracing::error!("an embedded interface file could not be read");
                Cow::Borrowed("")
            }
        }
    }

    fn unpack(self) -> Option<String> {
        let (len, data) = self.0.split_first_chunk::<4>()?;
        let mut out = vec![0u8; u32::from_le_bytes(*len) as usize];
        let written = miniz_oxide::inflate::decompress_slice_iter_to_slice(
            &mut out,
            std::iter::once(data),
            false,
            true,
        )
        .ok()?;
        out.truncate(written);
        String::from_utf8(out).ok()
    }
}

#[cfg(test)]
#[path = "../build/minify.rs"]
mod minify;

#[cfg(test)]
mod tests {
    use super::{Packed, minify};

    #[test]
    fn packed_files_round_trip() {
        for (packed, source) in [
            (packed!("ui/locales/pt-BR.json"), include_str!("../ui/locales/pt-BR.json")),
            (packed!("ui/pages/settings.html"), include_str!("../ui/pages/settings.html")),
            (packed!("ui/chrome/app.js"), include_str!("../ui/chrome/app.js")),
            (packed!("ui/shared/tokens.css"), include_str!("../ui/shared/tokens.css")),
        ] {
            let expected = match source.trim_start().chars().next() {
                Some('{') => minify::json(source),
                Some('<') => minify::html(source),
                _ if source.contains("\"use strict\"") => minify::js(source),
                _ => minify::css(source),
            };
            assert!(!expected.is_empty());
            assert_eq!(packed.text(), expected);
        }
    }

    #[test]
    fn damaged_data_is_empty_and_never_panics() {
        assert_eq!(Packed(b"").text(), "");
        assert_eq!(Packed(b"\x01").text(), "");
        assert_eq!(Packed(b"\x10\0\0\0not deflate").text(), "");
    }

    #[test]
    fn js_drops_comments_and_keeps_meaning() {
        for (source, expected) in [
            ("var a = 1; // one\nvar b = 2;", "var a=1;var b=2;"),
            ("a = b\n(c)", "a=b\n(c)"),
            ("return\nx", "return\nx"),
            ("a + +b - -c", "a+ +b- -c"),
            ("i++\n++j", "i++\n++j"),
            ("var u = 'http://x'; /* c */ f(\"// no\")", "var u='http://x';f(\"// no\")"),
            ("s.replace(/[/'\"]\\/ \\/\\//g, '')", "s.replace(/[/'\"]\\/ \\/\\//g,'')"),
            ("return /a b/.test(x) / 2 / y", "return/a b/.test(x)/2/y"),
            ("`a  ${ f(\"}\") }  // b`", "`a  ${ f(\"}\") }  // b`"),
            ("f(function () {\n  g();\n})\nh()", "f(function(){g();})\nh()"),
            ("a\n  .b()\n  .c()", "a.b().c()"),
            ("\"it\\\"s  // ok\" + 'a\\\\'", "\"it\\\"s  // ok\"+'a\\\\'"),
            ("x = \"São Paulo\" // ção", "x=\"São Paulo\""),
        ] {
            assert_eq!(minify::js(source), expected, "{source}");
        }
    }

    #[test]
    fn css_keeps_calc_selectors_and_strings() {
        for (source, expected) in [
            (".a .b > .c { width: calc(100% - (2 * var(--x))); }", ".a .b > .c{width:calc(100% - (2 * var(--x)))}"),
            (".a :hover, .b:not(.c) {\n  color: red;\n  /* x */\n}", ".a :hover,.b:not(.c){color:red}"),
            ("@media (max-width: 800px) and (hover) {\n  a { b: c; }\n}", "@media (max-width: 800px) and (hover){a{b:c}}"),
            (".q::after { content: \"a ; b { \"; }", ".q::after{content:\"a ; b { \"}"),
            (":root { --font: \"Segoe UI\", sans-serif; --e: 120ms ease; }", ":root{--font:\"Segoe UI\",sans-serif;--e:120ms ease}"),
            ("a { background: url(\"data:image/svg+xml,<svg a='b  c'/>\"); }", "a{background:url(\"data:image/svg+xml,<svg a='b  c'/>\")}"),
        ] {
            assert_eq!(minify::css(source), expected, "{source}");
        }
    }

    #[test]
    fn html_keeps_pre_and_textarea() {
        let source = "<div>\n  <!-- gone -->\n  <pre>\n  a  b\n</pre>\n  <textarea>\n <!-- kept -->\n</textarea>\n</div>\n";
        let out = minify::html(source);
        assert!(!out.contains("gone"));
        assert!(out.contains("<pre>\n  a  b\n</pre>"), "{out}");
        assert!(out.contains("<textarea>\n <!-- kept -->\n</textarea>"), "{out}");
    }
}
