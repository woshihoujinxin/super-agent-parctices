//! Embedded web client for Super Agent IM.
//!
//! A single-page chat client served by `im-service`. Keeping the assets inside
//! a Rust crate means the IM binary is self-contained and easy to deploy.

pub const INDEX_HTML: &str = include_str!("../web/index.html");
pub const STYLES_CSS: &str = include_str!("../web/styles.css");
pub const APP_JS: &str = include_str!("../web/app.js");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_are_present() {
        assert!(INDEX_HTML.contains("Super Agent"));
        assert!(STYLES_CSS.contains(".messages"));
        assert!(APP_JS.contains("/api/bootstrap"));
    }
}
