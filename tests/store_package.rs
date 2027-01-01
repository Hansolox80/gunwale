//! The package of the Microsoft Store: its manifest and pictures. `make_msix.ps1` needs Windows;
//! these mistakes show on every system.

use std::path::Path;

use gunwale::branding;

const MANIFEST: &str = include_str!("../packaging/windows/AppxManifest.xml");

#[test]
fn the_identity_is_the_one_of_partner_center() {
    for text in [
        r#"Name="AbstraktAgencia.Gunwale""#,
        r#"Publisher="CN=306DA842-4463-4E3F-B513-76E8239B2EFC""#,
        "<PublisherDisplayName>Abstrakt Agencia</PublisherDisplayName>",
        &format!("<DisplayName>{}</DisplayName>", branding::APP_NAME),
        r#"<rescap:Capability Name="runFullTrust" />"#,
        r#"<uap3:Protocol Name="http" "#,
        r#"<uap3:Protocol Name="https" "#,
    ] {
        assert!(MANIFEST.contains(text), "missing in the manifest: {text}");
    }
}

#[test]
fn each_language_of_the_browser_is_listed() {
    for (code, _) in gunwale::i18n::available_languages() {
        assert!(MANIFEST.contains(&format!("<Resource Language=\"{code}")), "{code}");
    }
}

#[test]
fn every_picture_has_its_sizes() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/windows/Assets");
    let size = |name: &str| image::image_dimensions(folder.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    let logos = [
        ("StoreLogo", 50, 50),
        ("Square44x44Logo", 44, 44),
        ("Square71x71Logo", 71, 71),
        ("Square150x150Logo", 150, 150),
        ("Wide310x150Logo", 310, 150),
        ("Square310x310Logo", 310, 310),
    ];
    assert_eq!(MANIFEST.matches("Assets\\").count(), logos.len());
    for (logo, width, height) in logos {
        assert!(MANIFEST.contains(&format!("Assets\\{logo}.png")), "{logo}");
        for scale in [100, 125, 150, 200, 400] {
            let scaled = |side: u32| (side * scale + 50) / 100;
            assert_eq!(size(&format!("{logo}.scale-{scale}.png")), (scaled(width), scaled(height)), "{logo} {scale}");
        }
    }
    // The taskbar and the Start menu use these, without a plate behind them.
    for side in [16, 24, 32, 48, 256] {
        for form in ["", "_altform-unplated", "_altform-lightunplated"] {
            assert_eq!(size(&format!("Square44x44Logo.targetsize-{side}{form}.png")), (side, side));
        }
    }
}

/// The Store updates its copy: every control of our own updates is in a part of Settings that such a
/// copy takes away before anything shows.
#[test]
fn the_store_copy_has_no_update_controls() {
    let page = include_str!("../ui/pages/settings.html");
    let code = include_str!("../ui/pages/settings.js");
    assert!(code.contains(r#"var store = MB.meta.fromStore ? "yes" : "no";"#) && code.contains("data.store === store"));
    for control in [
        r#"data-switch="updates.autoCheck""#,
        r#"data-switch="updates.autoInstall""#,
        r#"id="update-channel""#,
        r#"id="check-updates""#,
        r#"id="update-install""#,
    ] {
        let at = page.find(control).unwrap_or_else(|| panic!("not in Settings: {control}"));
        assert_eq!(page.matches(control).count(), 1, "{control}");
        let card = &page[page[..at].rfind(r#"<div class="card""#).expect("a card")..];
        assert!(card.starts_with(r#"<div class="card" data-store="no""#), "{control} shows in the Store copy");
    }
}
