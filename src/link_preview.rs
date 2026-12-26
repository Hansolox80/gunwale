//! The address of the link under the pointer, in a corner of the page. The page draws it
//! (`ui/shared/link_preview.js`), so it is the same on the three systems and costs no view of its
//! own. With the setting off nothing goes into a page.

use crate::platform::WindowThemeColors;

const SCRIPT: &str = include_str!(concat!(env!("OUT_DIR"), "/min/ui/shared/link_preview.js"));

/// Takes the preview out of a page.
pub const END: &str = "window.__mbLink&&window.__mbLink.end();";

type Rgb = (u8, u8, u8);

/// Its colours, made from the ones of the window: any theme has those, also one of the person's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    background: Rgb,
    text: Rgb,
    line: Rgb,
}

impl Look {
    pub fn of(window: WindowThemeColors) -> Self {
        let mix = |share: u32| {
            let one = |from: u8, to: u8| ((u32::from(from) * (100 - share) + u32::from(to) * share + 50) / 100) as u8;
            let (from, to) = (window.bg, window.text);
            (one(from.0, to.0), one(from.1, to.1), one(from.2, to.2))
        };
        Self { background: mix(6), text: mix(94), line: mix(20) }
    }

    fn to_js(self) -> String {
        let hex = |(r, g, b): Rgb| format!("#{r:02x}{g:02x}{b:02x}");
        format!(r#"{{bg:"{}",text:"{}",line:"{}"}}"#, hex(self.background), hex(self.text), hex(self.line))
    }
}

/// Puts the preview in the page that just started. `ours`: one of our own pages.
pub fn script(look: Look, ours: bool) -> String {
    format!("(function(){{{SCRIPT}\nmbLinkPreview({},{ours})}})();", look.to_js())
}

/// The theme changed while the page was open.
pub fn repaint(look: Look) -> String {
    format!("window.__mbLink&&window.__mbLink.look({});", look.to_js())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{CustomTheme, PrivateTint, Theme};

    fn contrast(a: Rgb, b: Rgb) -> f64 {
        let light = |(r, g, b): Rgb| {
            let one = |c: u8| {
                let c = f64::from(c) / 255.0;
                if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * one(r) + 0.7152 * one(g) + 0.0722 * one(b)
        };
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn it_can_be_read_in_every_theme() {
        for theme in Theme::ALL {
            let tints = [PrivateTint::Violet, PrivateTint::Slate, PrivateTint::Indigo, PrivateTint::Amber];
            for private in [None].into_iter().chain(tints.map(Some)) {
                let (bg, text, dark) = theme.window_colors_with_custom(private, &CustomTheme::default());
                let look = Look::of(WindowThemeColors { bg, text, dark, dark_pages: dark });
                assert!(contrast(look.background, look.text) >= 4.5, "{theme:?} {private:?}: {look:?}");
                assert!(look.line != look.background && look.background != bg, "{theme:?}: {look:?}");
            }
        }
    }

    #[test]
    fn the_script_carries_its_colours_and_nothing_else() {
        let look = Look::of(WindowThemeColors { bg: (0, 0, 0), text: (255, 255, 255), dark: true, dark_pages: true });
        assert_eq!(look.to_js(), r##"{bg:"#0f0f0f",text:"#f0f0f0",line:"#333333"}"##);
        let script = script(look, false);
        assert!(script.ends_with(&format!("mbLinkPreview({},false)}})();", look.to_js())));
        // It must work under any content security policy, and not run what a page wrote.
        for name in ["innerHTML", "eval(", "<style", "postMessage", "setInterval", "MutationObserver"] {
            assert!(!script.contains(name), "{name}");
        }
        assert!(script.len() < 7_000, "{} bytes go into every page", script.len());
    }
}
