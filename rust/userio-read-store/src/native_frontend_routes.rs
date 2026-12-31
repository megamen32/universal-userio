//! Exact native frontend dispatch selection and existing public static help pages.
pub(super) const LANDING: &[u8] = include_bytes!("../../../src/universal_userio/static/landing.html");

pub(super) fn selected(method: &str, target: &str) -> bool {
    method == "GET" && target.split('?').next().is_some_and(|path| {
        matches!(path, "/" | "/welcome" | "/app")
            || path.starts_with("/app/")
            || path.starts_with("/assets/")
            || path.starts_with("/app-assets/")
            || public_help_page(path).is_some()
    })
}

pub(super) fn public_page(path: &str) -> Option<&'static [u8]> {
    match path {
        "/welcome" => Some(LANDING),
        _ => public_help_page(path),
    }
}

/// The legacy help routes are exact public HTML aliases, not filesystem paths.
pub(super) fn public_help_page(path: &str) -> Option<&'static [u8]> {
    match path {
        "/docs" | "/docs/" | "/docs/index.html" => {
            Some(include_bytes!("../../../src/universal_userio/static/docs.html"))
        }
        "/connect-mcp" => {
            Some(include_bytes!("../../../src/universal_userio/static/connect-mcp.html"))
        }
        _ => None,
    }
}
