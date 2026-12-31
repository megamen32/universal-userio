//! Exact native frontend dispatch selection and existing public static help pages.
pub(super) const LANDING: &[u8] = include_bytes!("../../../src/universal_userio/static/landing.html");
const INDEX: &[u8] = include_bytes!("../../../src/universal_userio/static/index.html");

fn app_path(path: &str) -> bool {
    path == "/app" || path.starts_with("/app/")
}

/// Exact aliases of the legacy authenticated static account onboarding shell.
pub(super) fn account_path(path: &str) -> bool {
    matches!(path,
        "/accounts" | "/accounts/connect/new" | "/vk/connect/new"
        | "/matrix/connect/new" | "/mail/connect/new" | "/vk/community/connect/new"
        | "/vk/personal/connect/new" | "/gmail/connect/new")
}

pub(super) fn requires_principal(path: &str) -> bool {
    path == "/" || app_path(path) || account_path(path)
}

/// Render only after the actual frontend credential verifier admitted a principal.
pub(super) fn verified_page(path: &str) -> Option<Vec<u8>> {
    if path == "/" {
        Some(INDEX.to_vec())
    } else if app_path(path) {
        Some(std::str::from_utf8(INDEX).ok()?.replace("/assets/", "/app-assets/").into_bytes())
    } else if account_path(path) {
        Some(include_bytes!("../../../src/universal_userio/static/connect-accounts.html").to_vec())
    } else {
        None
    }
}


pub(super) fn selected(method: &str, target: &str) -> bool {
    method == "GET" && target.split('?').next().is_some_and(|path| {
        requires_principal(path) || path == "/welcome"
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
        "/connect-phone" => {
            Some(include_bytes!("../../../src/universal_userio/static/connect-phone.html"))
        }
        _ => None,
    }
}

fn encoded_query(value: &str) -> String {
    let mut result = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            result.push(byte as char);
        } else if byte == b' ' {
            result.push('+');
        } else {
            result.push_str(&format!("%{byte:02X}"));
        }
    }
    result
}
pub(super) fn unverified_redirect(path: &str, target: &str) -> Option<String> {
    if account_path(path) {
        Some("/login".into())
    } else {
        app_path(path).then(|| format!("/login?next={}", encoded_query(target)))
    }
}
