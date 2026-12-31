//! Private split of an already-received HTTP origin-form request target.
//! No request sending, URL fetch, principal parsing, authority or listener.
//! Legacy do_GET uses urlparse(path).path/query and parse_qs; preserving
//! parse_qsl(..., keep_blank_values=True)'s ordered pairs lets existing routes
//! apply their distinct ordinary/folder blank and duplicate semantics.

// The existing HTTP server bounds its entire request line to 65536 bytes.
// Transport still validates that complete line; this is a standalone upper
// bound on the already-received target, never a limit expansion.
const MAX_TARGET_BYTES: usize = 65_536;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadTargetError {
    InvalidTarget,
    TooLong,
}

/// The path stays encoded (the existing phone route owns its one unquote,
/// *after* its raw route capability check). Only query form pairs are decoded.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ParsedReadTarget<'a> {
    pub(crate) path: &'a str,
    pub(crate) decoded_query: Vec<(String, String)>,
}

impl ParsedReadTarget<'_> {
    /// Borrow the ordered pairs for the existing canonical request adapter.
    pub(crate) fn query_pairs(&self) -> Vec<(&str, &str)> {
        self.decoded_query
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect()
    }
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Exactly one form decoding pass: plus is a space, valid percent pairs
/// decode, invalid percent syntax remains literal, invalid UTF-8 is replaced
/// as in Python's unquote_plus(errors="replace"). Never recursively decode.
fn decode_form(value: &str) -> String {
    decode_percent(value, true)
}

/// One Python unquote pass over an already validated path component; plus
/// remains literal, unlike query form decoding. No routing/authority implied.
pub(crate) fn decode_path(value: &str) -> String {
    decode_percent(value, false)
}

/// Legacy source-cursor metadata decodes one complete path suffix, not a
/// conversation component. Preserve literal plus/slash and malformed escapes.
pub(crate) fn decode_source_cursor_path(path: &str) -> Option<String> {
    let source = path.strip_prefix("/v1/source-cursors/")?;
    Some(
        decode_path(source)
            .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
            .to_owned(),
    )
}

fn decode_percent(value: &str, form: bool) -> String {
    let source = value.as_bytes();
    let mut decoded = Vec::with_capacity(source.len());
    let mut i = 0;
    while i < source.len() {
        match source[i] {
            b'+' if form => decoded.push(b' '),
            b'%' if i + 2 < source.len() => {
                if let (Some(a), Some(b)) = (hex(source[i + 1]), hex(source[i + 2])) {
                    decoded.push(a * 16 + b);
                    i += 3;
                    continue;
                }
                decoded.push(b'%');
            }
            byte => decoded.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// Conservative origin-form subset of Python urlsplit/urlparse, not a general
/// URL parser. Refuse absolute/network-path/fragment forms, literal ASCII
/// controls/spaces, backslash or semicolon path parameters rather than silently
/// normalize them. In particular old urlparse may strip final path parameters;
/// that legacy alias is intentionally not accepted here. Query semicolons are
/// data (Python 3.12 separator='&'). Input is already received UTF-8 text;
/// raw request-line decoding remains the future transport's responsibility.
pub(crate) fn parse_read_target(target: &str) -> Result<ParsedReadTarget<'_>, ReadTargetError> {
    if target.len() > MAX_TARGET_BYTES {
        return Err(ReadTargetError::TooLong);
    }
    if !target.starts_with('/')
        || target.starts_with("//")
        || target
            .bytes()
            .any(|b| b.is_ascii_control() || matches!(b, b' ' | b'#'))
    {
        return Err(ReadTargetError::InvalidTarget);
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path.bytes().any(|b| matches!(b, b'\\' | b';')) {
        return Err(ReadTargetError::InvalidTarget);
    }
    // CPython parse_qsl ignores empty separator fields even with keep_blank;
    // a bare key, empty key with '=', and first '=' split are otherwise kept.
    let decoded_query = query
        .split('&')
        .filter(|field| !field.is_empty())
        .map(|field| {
            let (key, value) = field.split_once('=').unwrap_or((field, ""));
            (decode_form(key), decode_form(value))
        })
        .collect();
    Ok(ParsedReadTarget {
        path,
        decoded_query,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn exact_ordered_python_origin_form_cases_and_explicit_refusals() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/private_read_target.json"))
                .unwrap();
        for case in fixture["accepted"].as_array().unwrap() {
            let target = case["target"].as_str().unwrap();
            let parsed = parse_read_target(target).unwrap();
            assert_eq!(parsed.path, case["path"].as_str().unwrap(), "{target}");
            let expected: Vec<_> = case["pairs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
                .collect();
            assert_eq!(parsed.query_pairs(), expected, "{target}");
        }
        for case in fixture["refused"].as_array().unwrap() {
            let target = case["target"].as_str().unwrap();
            assert_eq!(
                parse_read_target(target),
                Err(ReadTargetError::InvalidTarget),
                "{}: {}",
                target,
                case["reason"]
            );
        }
    }

    #[test]
    fn exact_byte_bound_and_no_double_decode() {
        let prefix = "/v1/conversations?x=";
        let target = format!("{prefix}{}", "a".repeat(MAX_TARGET_BYTES - prefix.len()));
        assert_eq!(target.len(), MAX_TARGET_BYTES);
        assert!(parse_read_target(&target).is_ok());
        assert_eq!(
            parse_read_target(&(target + "a")),
            Err(ReadTargetError::TooLong)
        );
        let parsed =
            parse_read_target("/v1/conversations/%252F/phone-history?before=%252F").unwrap();
        assert_eq!(parsed.path, "/v1/conversations/%252F/phone-history");
        assert_eq!(parsed.query_pairs(), [("before", "%2F")]);
    }
}

#[cfg(test)]
#[test]
fn source_cursor_path_selection_one_unquote_and_python_strip() {
    for (path, expected) in [
        ("/v1/source-cursors/%20mail%20", Some("mail")),
        ("/v1/source-cursors//matrix%2F", Some("/matrix/")),
        ("/v1/source-cursors/%252F", Some("%2F")),
        ("/v1/source-cursors/foo+bar", Some("foo+bar")),
        ("/v1/source-cursors/%GG", Some("%GG")),
        ("/v1/source-cursors/%FF", Some("�")),
        ("/v1/source-cursors/%E3%80%80%20", Some("")),
        ("/v1/source-cursors/", Some("")),
        ("/v1/other/mail", None),
    ] {
        assert_eq!(decode_source_cursor_path(path).as_deref(), expected, "{path}");
    }
}
