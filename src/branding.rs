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

/// GitHub repository owner (used by the lightweight update checker and links).
pub const REPO_OWNER: &str = "Hansolox80";

/// GitHub repository name (used by the lightweight update checker and links).
pub const REPO_NAME: &str = "gunwale";

/// Source repository URL.
pub const REPOSITORY_URL: &str = "https://github.com/Hansolox80/gunwale";

/// GitHub Releases API endpoint for checking the latest version.
pub fn releases_api_url() -> String {
    format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest")
}

/// GitHub Releases API endpoint listing recent releases (including pre-releases).
pub fn releases_list_api_url() -> String {
    format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases?per_page=10")
}

/// Human-facing GitHub Releases page URL.
pub fn releases_page_url() -> String {
    format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/latest")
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
}
