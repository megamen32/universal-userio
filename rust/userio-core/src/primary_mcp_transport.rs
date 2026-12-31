//! Pure primary MCP transport preflight for an ordinary request subset.
//! Expected base must come from the deployment's trusted server context,
//! never the unverified Host/Forwarded headers. No credential, authority,
//! listener, operation invocation, or schema-normalized argument receipt.
use serde_json::{json, Value};

const MODERN: &str = "2026-07-28";
const LEGACY: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];
const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT: &str = "io.modelcontextprotocol/clientCapabilities";
const MAX_STORAGE_BYTES: u64 = 1_000_000_000;
const MAX_BODY: u64 = 4 * ((MAX_STORAGE_BYTES + 2) / 3) + 1_000_000;

/// Inputs are observations of unique headers after the HTTP parser. Duplicate
/// or ambiguous headers and unverifiable deployment base must be refused by
/// that parser/caller. Proxy permission is never available to primary MCP.
pub struct FrameHeaders<'a> {
    pub origin: Option<&'a str>,
    pub version: Option<&'a str>,
    pub content_type: Option<&'a str>,
    pub method: Option<&'a str>,
    pub name: Option<&'a str>,
    pub proxy_allowed: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    Origin,
    Proxy,
    BodyLength,
    Json,
    Envelope,
    ContentType,
    Version,
    Method,
    Name,
}

// Conservative ordinary ASCII authority subset of urlparse: retain the
// exact netloc (including explicit port) for comparison, never normalize
// default ports, decode userinfo, follow a redirect, or resolve DNS.
fn base_parts(raw: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = raw.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty()
        || !rest.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':' | b'[' | b']')
        })
    {
        return None;
    }
    if let Some(ip) = rest.strip_prefix('[') {
        let (host, tail) = ip.split_once(']')?;
        host.parse::<std::net::Ipv6Addr>().ok()?;
        if !tail.is_empty() {
            valid_port(tail.strip_prefix(':')?)?;
        }
    } else {
        let (host, port) = match rest.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (rest, None),
        };
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        {
            return None;
        }
        if let Some(port) = port {
            valid_port(port)?;
        }
    }
    Some((scheme, rest))
}

fn valid_port(port: &str) -> Option<()> {
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    port.parse::<u16>().ok().map(|_| ())
}

fn origin_matches(base: &str, origin: Option<&str>) -> bool {
    let Some((scheme, authority)) = base_parts(base) else {
        return false;
    };
    match origin.filter(|value| !value.is_empty()) {
        None => true,
        Some(value) => base_parts(value).is_some_and(|(other_scheme, other_authority)| {
            scheme == other_scheme && authority.eq_ignore_ascii_case(other_authority)
        }),
    }
}

/// Returns the exact ordinary JSON-RPC envelope after the legacy HTTP modern
/// metadata injection and binding checks. It is not authenticated, admitted,
/// schema-normalized or callable. Notifications/batches and malformed frames
/// deliberately remain outside this narrower proof-free operation subset.
pub fn observe_frame(
    expected_base: &str,
    headers: FrameHeaders<'_>,
    declared_len: u64,
    body: &[u8],
) -> Result<Value, FrameError> {
    use FrameError::*;
    if !origin_matches(expected_base, headers.origin) {
        return Err(Origin);
    }
    observe_origin_checked_frame(headers, declared_len, body)
}

/// Exact existing _mcp_origin_allowed early return for an absent/empty
/// Origin. No base inference, present-origin acceptance, credential or
/// authority. The actual raw header receiver must prove uniqueness.
pub fn observe_frame_without_origin(
    headers: FrameHeaders<'_>,
    declared_len: u64,
    body: &[u8],
) -> Result<Value, FrameError> {
    if headers.origin.is_some_and(|origin| !origin.is_empty()) {
        return Err(FrameError::Origin);
    }
    observe_origin_checked_frame(headers, declared_len, body)
}

fn observe_origin_checked_frame(
    headers: FrameHeaders<'_>,
    declared_len: u64,
    body: &[u8],
) -> Result<Value, FrameError> {
    use FrameError::*;
    if headers.proxy_allowed {
        return Err(Proxy);
    }
    if declared_len == 0 || declared_len > MAX_BODY || declared_len != body.len() as u64 {
        return Err(BodyLength);
    }
    let mut request: Value = serde_json::from_slice(body).map_err(|_| Json)?;
    let object = request.as_object_mut().ok_or(Envelope)?;
    let initialized_notification = object.get("method").and_then(Value::as_str)
        == Some("notifications/initialized")
        && object.get("id").map_or(true, Value::is_null);
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || (object.get("id").map_or(true, Value::is_null) && !initialized_notification)
        || object.get("method").and_then(Value::as_str).is_none()
    {
        return Err(Envelope);
    }
    let request_version = object
        .get("params")
        .and_then(|params| params.get("_meta"))
        .and_then(|meta| meta.get(VERSION));
    if headers.version == Some(MODERN) && request_version.map_or(true, Value::is_null) {
        let params = object.entry("params").or_insert_with(|| json!({}));
        if params.is_null() {
            *params = json!({});
        }
        let params = params.as_object_mut().ok_or(Envelope)?;
        let meta = params
            .entry("_meta")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or(Version)?;
        meta.entry(VERSION).or_insert_with(|| json!(MODERN));
        meta.entry(CLIENT).or_insert_with(|| json!({}));
    }
    let method = object
        .get("method")
        .and_then(Value::as_str)
        .ok_or(Envelope)?;
    let params = object
        .get("params")
        .map(|v| v.as_object().ok_or(Envelope))
        .transpose()?;
    let meta = params
        .and_then(|m| m.get("_meta"))
        .and_then(Value::as_object);
    let version = meta.and_then(|m| m.get(VERSION));
    let modern = version.and_then(Value::as_str) == Some(MODERN) || headers.version == Some(MODERN);
    if modern {
        if initialized_notification {
            return Err(Method);
        }
        if !headers.content_type.is_some_and(|v| {
            v.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .eq_ignore_ascii_case("application/json")
        }) {
            return Err(ContentType);
        }
        if version.and_then(Value::as_str) != Some(MODERN) || headers.version != Some(MODERN) {
            return Err(Version);
        }
        if headers.method != Some(method) {
            return Err(Method);
        }
        let expected_name = match method {
            "tools/call" => params.and_then(|p| p.get("name")),
            "resources/read" => params.and_then(|p| p.get("uri")),
            _ => None,
        };
        if let Some(name) = expected_name.filter(|v| !v.is_null()) {
            if name.as_str().is_none() || headers.name != name.as_str() {
                return Err(Name);
            }
        }
        if !meta
            .and_then(|m| m.get(CLIENT))
            .is_some_and(Value::is_object)
        {
            return Err(Version);
        }
    } else if version.is_some()
        && !version
            .and_then(Value::as_str)
            .is_some_and(|v| LEGACY.contains(&v))
    {
        return Err(Version);
    }
    Ok(request)
}
