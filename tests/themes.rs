//! The themes of `ui/shared/tokens.css`: they can be read, and the window has the same colours.

use gunwale::config::{CustomTheme, PrivateTint, Theme};

const TOKENS: &str = include_str!("../ui/shared/tokens.css");

type Rgb = (u8, u8, u8);

/// The value of `name` in the block that starts with `selector`.
fn value<'a>(selector: &str, name: &str) -> Option<&'a str> {
    let block = TOKENS.split_once(selector)?.1.split_once('}')?.0;
    let line = block.lines().find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(':'))?;
    Some(line.trim().trim_end_matches(';'))
}

fn id(theme: Theme) -> String {
    serde_json::to_value(theme).unwrap().as_str().unwrap().to_owned()
}

/// What the theme says, or what it takes from the first block.
fn token(theme: Theme, name: &str) -> &'static str {
    let own = value(&format!(":root[data-theme=\"{}\"]", id(theme)), name);
    own.or_else(|| value(":root", name)).unwrap_or_else(|| panic!("{theme:?} has no {name}"))
}

fn rgb(hex: &str) -> Rgb {
    let part = |i: usize| u8::from_str_radix(hex.get(i..i + 2).unwrap(), 16).unwrap();
    assert!(hex.len() == 7 && hex.starts_with('#'), "{hex}");
    (part(1), part(3), part(5))
}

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

fn presets() -> impl Iterator<Item = Theme> {
    Theme::ALL.into_iter().filter(|&theme| theme != Theme::Custom)
}

#[test]
fn the_window_has_the_colours_of_the_top_bar() {
    for theme in presets() {
        let (bg, text, dark) = theme.window_colors_with_custom(None, &CustomTheme::default());
        assert_eq!(bg, rgb(token(theme, "--bg-chrome")), "{theme:?}");
        assert_eq!(text, rgb(token(theme, "--text-primary")), "{theme:?}");
        assert_eq!(token(theme, "color-scheme"), if dark { "dark" } else { "light" }, "{theme:?}");
        assert_eq!(theme.accent(), token(theme, "--theme-accent"), "{theme:?}");
        assert_eq!(theme.is_dark(), dark, "{theme:?}");
    }
}

/// A colour that is missing there would stay the one of the theme, next to those of the system.
#[test]
fn high_contrast_has_every_colour_of_the_system() {
    // Parts of a colour, a fill that carries its own white text, and what tells groups apart.
    let stays = |name: &str| name.ends_with("-rgb") || name.starts_with("--group-") || matches!(name, "--danger-fill" | "--scrim");
    let block = TOKENS.split_once(":root {").unwrap().1.split_once("\n}").unwrap().0;
    let mut seen = 0;
    for (name, colour) in block.lines().filter_map(|line| line.trim().split_once(": ")) {
        if name.starts_with("--") && !stays(name) && (colour.contains('#') || colour.contains("rgb")) {
            let system = value("@media (forced-colors: active)", name).unwrap_or_else(|| panic!("{name} is missing"));
            assert!(system.contains("Canvas") || system.contains("Highlight") || system.contains("LinkText"), "{name}: {system}");
            assert!(system.ends_with(" !important"), "{name}: the scripts would win");
            seen += 1;
        }
    }
    assert!(seen > 25, "{seen}");
}

#[test]
fn private_windows_too() {
    let tints = [
        (PrivateTint::Violet, "violet"),
        (PrivateTint::Slate, "slate"),
        (PrivateTint::Indigo, "indigo"),
        (PrivateTint::Amber, "amber"),
    ];
    for (tint, name) in tints {
        for (theme, polarity) in [(Theme::DefaultDark, ""), (Theme::CleanLight, "[data-polarity=\"light\"]")] {
            let selector = format!("\n:root{polarity}[data-private-tint=\"{name}\"]");
            let css = value(&selector, "--private-chrome").unwrap_or_else(|| panic!("{selector}"));
            let (bg, text, _) = theme.window_colors_with_custom(Some(tint), &CustomTheme::default());
            assert_eq!(bg, rgb(css), "{tint:?} {theme:?}");
            assert!(contrast(bg, text) >= 7.0, "{tint:?} {theme:?}");
            let badge = rgb(value(&selector, "--private-tint").unwrap());
            assert!(contrast(bg, badge) >= 4.5, "{tint:?} {theme:?}: {}", contrast(bg, badge));
        }
    }
    let nord = Theme::NordDark;
    let own = nord.window_colors_with_custom(Some(PrivateTint::Theme), &CustomTheme::default());
    assert_eq!(own, nord.window_colors_with_custom(None, &CustomTheme::default()));
}

/// WCAG AA for every text on everything it is written on.
#[test]
fn every_theme_can_be_read() {
    let mut weak = Vec::new();
    for theme in presets() {
        for text in ["--text-primary", "--text-secondary", "--text-tertiary", "--warning", "--danger", "--success"] {
            for back in ["--bg-chrome", "--bg-page", "--bg-surface", "--bg-elevated", "--bg-input", "--bg-card-inset"] {
                let ratio = contrast(rgb(token(theme, text)), rgb(token(theme, back)));
                if ratio < 4.5 {
                    weak.push(format!("{theme:?}: {text} on {back} {ratio:.2}"));
                }
            }
        }
    }
    assert!(weak.is_empty(), "{weak:#?}");
}

/// A preset that Settings offers but tokens.css doesn't know would silently look like the usual one.
/// The miniature in Settings and in the welcome page shows the colours that the theme really has.
#[test]
fn the_miniature_has_the_colours_of_the_theme() {
    let pages = include_str!("../ui/pages/pages.css");
    for theme in presets() {
        let block = pages.split_once(&format!("[data-theme-preview=\"{}\"] {{", id(theme))).expect("a miniature").1;
        let block = block.split_once('}').unwrap().0;
        for (small, real) in [
            ("--tp-bg", "--bg-chrome"),
            ("--tp-page", "--bg-page"),
            ("--tp-tab", "--bg-elevated"),
            ("--tp-omni", "--bg-surface"),
            ("--tp-ink", "--text-primary"),
            ("--tp-accent", "--theme-accent"),
        ] {
            assert!(block.contains(&format!("{small}: {};", token(theme, real))), "{theme:?}: {small} is not {real}");
        }
    }
}

#[test]
fn every_theme_has_its_block_its_miniature_and_its_name() {
    let pages = include_str!("../ui/pages/pages.css");
    let offered = include_str!("../ui/shared/common.js");
    let names: serde_json::Value = serde_json::from_str(include_str!("../ui/locales/en.json")).unwrap();
    for theme in Theme::ALL {
        let id = id(theme);
        assert!(theme == Theme::Custom || TOKENS.contains(&format!(":root[data-theme=\"{id}\"] {{")) || theme == Theme::DefaultDark, "{id}");
        assert!(pages.contains(&format!("[data-theme-preview=\"{id}\"]")), "{id} has no miniature");
        assert!(offered.contains(&format!("\"{id}\"")), "Settings doesn't offer {id}");
        assert!(names["settings"]["appearance"]["themes"][&id].is_string(), "{id} has no name");
    }
}

#[test]
fn the_loading_spinner_turns_in_steps_on_linux() {
    // Turning smoothly it took 11 % of a core for as long as a page loaded, 35 % on a slow processor.
    let chrome = concat!(env!("CARGO_MANIFEST_DIR"), "/ui/chrome");
    let style = std::fs::read_to_string(format!("{chrome}/styles.css")).unwrap().replace('\r', "");
    assert!(style.contains(":root[data-os=\"linux\"] .spinner {\n  animation-timing-function: steps(8);\n}"));
    let script = std::fs::read_to_string(format!("{chrome}/app.js")).unwrap();
    assert!(script.contains("dataset.os = MB.meta.platform"));
}

#[test]
fn no_page_of_ours_draws_a_conic_gradient() {
    // The graphics process of Windows took 200 ms to prepare one, once after each start: the first
    // opening of Settings stood still for that long, half drawn.
    let mut folders = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/ui"))];
    let mut looked_at = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|end| end == "css" || end == "js" || end == "html") {
                looked_at += 1;
                assert!(!std::fs::read_to_string(&path).unwrap().contains("conic-gradient("), "{path:?}");
            }
        }
    }
    assert!(looked_at > 20, "only {looked_at} files");
}
