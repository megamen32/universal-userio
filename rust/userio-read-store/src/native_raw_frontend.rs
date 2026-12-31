//! Exact currently shipped public asset graph and verified staged app shell.
//! The existing static sources are embedded, never opened from request paths.
use super::{raw_http_head::RawRequestHead, frontend_routes::{public_page, LANDING}, NativeReadReply, NativeWebSessionReply};
use crate::{
    auth_startup_config::SelectedAuthStartup, configured_auth_match::ProxyRouteEligibility,
    ReadStore,
};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

macro_rules! web_asset {
    ($relative:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../src/universal_userio/static/",
            $relative
        ))
    };
}
const INDEX: &[u8] = web_asset!("index.html");

fn public_asset(name: &str) -> Option<(&'static str, &'static [u8])> {
    Some(match name {
        "userio-onboarding.css" => ("text/css", web_asset!("assets/userio-onboarding.css")),
        "userio-onboarding-theme.js" => (
            "text/javascript",
            web_asset!("assets/userio-onboarding-theme.js"),
        ),
        "index-BxuAv54N.js" => ("text/javascript", web_asset!("assets/index-BxuAv54N.js")),
        "index-DClPV7ZK.css" => ("text/css", web_asset!("assets/index-DClPV7ZK.css")),
        "geist-cyrillic-ext-wght-normal-DjL33-gN.woff2" => (
            "font/woff2",
            web_asset!("assets/geist-cyrillic-ext-wght-normal-DjL33-gN.woff2"),
        ),
        "geist-cyrillic-wght-normal-BEAKL7Jp.woff2" => (
            "font/woff2",
            web_asset!("assets/geist-cyrillic-wght-normal-BEAKL7Jp.woff2"),
        ),
        "geist-latin-ext-wght-normal-DC-KSUi6.woff2" => (
            "font/woff2",
            web_asset!("assets/geist-latin-ext-wght-normal-DC-KSUi6.woff2"),
        ),
        "geist-latin-wght-normal-BgDaEnEv.woff2" => (
            "font/woff2",
            web_asset!("assets/geist-latin-wght-normal-BgDaEnEv.woff2"),
        ),
        "geist-vietnamese-wght-normal-6IgcOCM7.woff2" => (
            "font/woff2",
            web_asset!("assets/geist-vietnamese-wght-normal-6IgcOCM7.woff2"),
        ),
        _ => return None,
    })
}
fn response(status: u16, error: &str) -> NativeWebSessionReply {
    NativeWebSessionReply::Json(NativeReadReply {
        status,
        body: json!({"error":error}),
    })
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
fn safe_app_path(path: &str) -> bool {
    path.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/-_.~".contains(&b))
        && !path.contains("//")
        && !path.split('/').any(|part| matches!(part, "." | ".."))
}
pub(super) fn serve_frontend(
    head: &RawRequestHead,
    policy: &SelectedAuthStartup,
    store: &ReadStore,
) -> NativeWebSessionReply {
    if head.method() != "GET" {
        return response(403, "forbidden");
    }
    let target = head.raw_target();
    let path = target.split_once('?').map_or(target, |(path, _)| path);
    if let Some(name) = path
        .strip_prefix("/assets/")
        .or_else(|| path.strip_prefix("/app-assets/"))
    {
        return match public_asset(name) {
            Some((content_type, body)) => NativeWebSessionReply::Static {
                content_type,
                body: body.to_vec(),
            },
            None => response(404, "not_found"),
        };
    }
    if let Some(page) = public_page(path) {
        return NativeWebSessionReply::Html(page.to_vec());
    }
    let app = path == "/app" || path.starts_with("/app/");
    if (path != "/" && !app) || !safe_app_path(path) {
        return response(404, "not_found");
    }
    let headers: Vec<_> = head.header_pairs().collect();
    if headers.iter().any(|(key, _)| {
        key.eq_ignore_ascii_case("Forwarded") || key.eq_ignore_ascii_case("X-Forwarded-Proto")
    }) {
        return response(403, "forbidden");
    }
    let Ok(stamp) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return response(503, "read service unavailable");
    };
    // Same exact lazy configured/stored/web credential verifier as existing direct
    // routes. No proxy or visitor admission manufactured for the staged listener.
    match store.observe_http_credentials(
        policy,
        &headers,
        stamp.as_secs_f64(),
        Some(ProxyRouteEligibility::Denied),
    ) {
        Ok(Some(_)) => {
            if app {
                let Ok(index) = std::str::from_utf8(INDEX) else {
                    return response(503, "read service unavailable");
                };
                NativeWebSessionReply::Html(index.replace("/assets/", "/app-assets/").into_bytes())
            } else {
                NativeWebSessionReply::Html(INDEX.to_vec())
            }
        }
        Ok(None) if app => NativeWebSessionReply::Redirect {
            location: format!("/login?next={}", encoded_query(target)),
            cookie: None,
        },
        Ok(None) => NativeWebSessionReply::Html(LANDING.to_vec()),
        Err(_) => response(503, "read service unavailable"),
    }
}
