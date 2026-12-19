//! Product identity.
//!
//! The product name is provisional. Every user-visible or on-disk reference to
//! it must come from this module so a rename is a one-file change. The UI never
//! hard-codes the name either: it receives it through the generated `/i18n.js`
//! script (see `protocol.rs`), and locale strings use the `{app}` placeholder.

/// Human-readable product name shown in the window title and UI.
pub const APP_NAME: &str = "mBrowser";

/// Reverse-DNS application identifier (used for OS integration).
pub const APP_ID: &str = "dev.mbrowser.Browser";

/// Scheme used for internal pages, e.g. `mbrowser://settings`.
pub const PROTOCOL_SCHEME: &str = "mbrowser";

/// Directory name used under the OS config/data directories.
pub const CONFIG_DIR_NAME: &str = "mBrowser";

/// Organisation segment used by `directories::ProjectDirs` (macOS / Windows).
pub const ORGANIZATION: &str = "mBrowser Project";

/// Qualifier segment used by `directories::ProjectDirs` (macOS bundle style).
pub const QUALIFIER: &str = "dev";

/// Application version, taken from `Cargo.toml`.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Source repository (placeholder until the project is published).
pub const REPOSITORY_URL: &str = "https://github.com/your-org/your-browser";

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
}
