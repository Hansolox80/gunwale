//! Product identity for Gunwale.
//!
//! Every user-visible or on-disk reference to the product identity comes from
//! this module. The UI never hard-codes the name either: it receives it through
//! the generated `/i18n.js` script (see `protocol.rs`), and locale strings use
//! the `{app}` placeholder.

/// Human-readable product name shown in the window title and UI.
pub const APP_NAME: &str = "Gunwale";

/// Reverse-DNS application identifier (used for OS integration).
pub const APP_ID: &str = "dev.gunwale.Browser";

/// Scheme used for internal pages, e.g. `gunwale://settings`.
pub const PROTOCOL_SCHEME: &str = "gunwale";

/// Directory name used under the OS config/data directories.
pub const CONFIG_DIR_NAME: &str = "Gunwale";

/// Organisation segment used by `directories::ProjectDirs` (macOS / Windows).
pub const ORGANIZATION: &str = "Gunwale Project";

/// Qualifier segment used by `directories::ProjectDirs` (macOS bundle style).
pub const QUALIFIER: &str = "dev";

/// Application version, taken from `Cargo.toml`.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The commit of this build, when it was built from the repository (`build.rs`).
pub const BUILD: Option<&str> = option_env!("GW_BUILD");

/// Whether this copy comes from the Microsoft Store, which updates and removes it (`--features store`).
pub const FROM_STORE: bool = cfg!(feature = "store");

/// Release codename shown on the About page and metadata.
pub const CODENAME: &str = "Keel";

/// Compact human-facing version derived from a semver string:
/// `"1.0.0-beta.2"` -> `"1.0-b2"`, `"1.0.0-rc.1"` -> `"1.0-rc1"`,
/// `"1.0.0"` -> `"1.0"`, `"1.0.1"` -> `"1.0.1"`.
pub fn format_display_version(version: &str) -> String {
    let (core, pre) = match version.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (version, None),
    };
    let mut parts = core.split('.');
    let base = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(major), Some(minor), Some("0"), None) => format!("{major}.{minor}"),
        _ => core.to_string(),
    };
    let Some(pre) = pre.filter(|p| !p.is_empty()) else {
        return base;
    };
    let tag = if let Some(n) = pre.strip_prefix("beta.") {
        format!("b{n}")
    } else if pre == "beta" {
        "b".to_string()
    } else if let Some(n) = pre.strip_prefix("alpha.") {
        format!("a{n}")
    } else if pre == "alpha" {
        "a".to_string()
    } else if let Some(n) = pre.strip_prefix("rc.") {
        format!("rc{n}")
    } else {
        pre.to_string()
    };
    format!("{base}-{tag}")
}

/// Compact human-facing version derived dynamically from [`APP_VERSION`].
pub fn display_version() -> String {
    format_display_version(APP_VERSION)
}

/// Release channel name for `version` (`"Open Sea"` for pre-releases, `"Harbor"` for stable).
pub fn channel_name_for(version: &str) -> &'static str {
    if version.contains('-') { "Open Sea" } else { "Harbor" }
}

/// Release channel name derived dynamically from [`APP_VERSION`].
pub fn channel_name() -> &'static str {
    channel_name_for(APP_VERSION)
}

/// GitHub repository owner (used by the lightweight update checker and links).
pub const REPO_OWNER: &str = "Hansolox80";

/// GitHub repository name (used by the lightweight update checker and links).
pub const REPO_NAME: &str = "gunwale";

/// Source repository URL.
pub const REPOSITORY_URL: &str = "https://github.com/Hansolox80/gunwale";

/// Where somebody who wants to can give money to the project. Nothing in the browser depends on it.
pub const SUPPORT_URL: &str = "https://patreon.com/gunwale";

/// GitHub Releases API endpoint for checking the latest version.
pub fn releases_api_url() -> String {
    format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest")
}

/// GitHub Releases API endpoint listing recent releases (including pre-releases).
pub fn releases_list_api_url() -> String {
    format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases?per_page=10")
}

/// Human-facing GitHub Releases page URL (`/latest` does not exist while there are only pre-releases).
pub fn releases_page_url() -> String {
    format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases")
}

/// License identifier shown on the About page.
pub const LICENSE: &str = "MIT";

/// Builds `"<scheme>://<host>"` for an internal page host such as `settings`.
pub fn internal_url(host: &str) -> String {
    format!("{PROTOCOL_SCHEME}://{host}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_url_uses_scheme_constant() {
        assert_eq!(internal_url("newtab"), format!("{PROTOCOL_SCHEME}://newtab"));
    }

    #[test]
    fn releases_urls_match_repo_constants() {
        assert_eq!(releases_api_url(), format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest"));
        assert_eq!(
            releases_list_api_url(),
            format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases?per_page=10")
        );
    }

    #[test]
    fn display_version_formats_semver_variants() {
        assert_eq!(format_display_version("1.0.0-beta.2"), "1.0-b2");
        assert_eq!(format_display_version("1.0.0-rc.1"), "1.0-rc1");
        assert_eq!(format_display_version("1.0.0-alpha.3"), "1.0-a3");
        assert_eq!(format_display_version("1.0.0"), "1.0");
        assert_eq!(format_display_version("1.0.1"), "1.0.1");
        assert_eq!(format_display_version("1.1.0-beta.1"), "1.1-b1");
        assert_eq!(format_display_version("2.3.1-beta.4"), "2.3.1-b4");
        assert_eq!(display_version(), format_display_version(APP_VERSION));
    }

    #[test]
    fn channel_name_reflects_prerelease_state() {
        assert_eq!(channel_name_for("1.0.0-beta.2"), "Open Sea");
        assert_eq!(channel_name_for("1.0.0-rc.1"), "Open Sea");
        assert_eq!(channel_name_for("1.0.0"), "Harbor");
        assert_eq!(channel_name_for("1.0.1"), "Harbor");
        assert_eq!(channel_name(), channel_name_for(APP_VERSION));
        assert_eq!(CODENAME, "Keel");
    }
}
