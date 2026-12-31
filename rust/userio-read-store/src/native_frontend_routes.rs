//! Exact native frontend dispatch selection and existing public static page.
pub(super) const LANDING: &[u8] = include_bytes!("../../../src/universal_userio/static/landing.html");

pub(super) fn selected(method: &str, target: &str) -> bool {
    method == "GET" && target.split('?').next().is_some_and(|path| {
        matches!(path, "/" | "/welcome" | "/app")
            || path.starts_with("/app/")
            || path.starts_with("/assets/")
            || path.starts_with("/app-assets/")
    })
}

pub(super) fn public_page(path: &str) -> Option<&'static [u8]> {
    match path {
        "/welcome" => Some(LANDING),
        _ => None,
    }
}
