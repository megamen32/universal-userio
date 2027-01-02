//! Pure decoded-query and response contract for the existing phone-history route.
//! No route activation, authentication, database, provider or audio enrichment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PhoneHistoryQuery {
    pub before_message_id: String,
    pub limit: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HttpError {
    pub status: u16,
    pub error: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PhoneHistoryFailure {
    ReadCapabilityDisabled,
    InvalidCursor,
    ConversationNotFound,
    NotPhone,
    AnchorNotFound,
    Storage,
    InvalidResponse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PhoneHistoryPageEnvelope<M> {
    pub conversation_id: String,
    pub messages: Vec<M>,
    pub oldest_id: String,
    pub has_more: bool,
}

pub(crate) fn failure_response(failure: PhoneHistoryFailure) -> HttpError {
    let (status, error) = match failure {
        PhoneHistoryFailure::ReadCapabilityDisabled => (403, "read_capability_disabled"),
        PhoneHistoryFailure::InvalidCursor => (400, "invalid phone history cursor"),
        PhoneHistoryFailure::ConversationNotFound => (404, "conversation not found"),
        PhoneHistoryFailure::NotPhone => (400, "phone history requires a phone conversation"),
        PhoneHistoryFailure::AnchorNotFound => (400, "phone history cursor is not in this conversation"),
        // The existing handler does not explicitly map SQLite exceptions.
        // Fail closed rather than exposing storage internals. This adapter
        // is not a full HTTP migration or an authorization entrypoint.
        PhoneHistoryFailure::Storage => (500, "phone history unavailable"),
        PhoneHistoryFailure::InvalidResponse => (500, "invalid phone history response"),
    };
    HttpError { status, error: error.into() }
}

// Unicode decimal zeroes, including the Unicode 14/15 additions. Python 3.12
// uses decimal digits for int(str), not the broader numeric property.
const DECIMAL_ZEROES: &[u32] = &[
    0x30, 0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6,
    0xc66, 0xce6, 0xd66, 0xde6, 0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0,
    0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90, 0x1b50, 0x1bb0, 0x1c40, 0x1c50,
    0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10, 0x104a0,
    0x10d30, 0x11066, 0x110f0, 0x11136, 0x111d0, 0x112f0, 0x11450, 0x114d0,
    0x11650, 0x116c0, 0x11730, 0x118e0, 0x11950, 0x11c50, 0x11d50, 0x11da0,
    0x11f50, 0x16a60, 0x16ac0, 0x16b50, 0x1d7ce, 0x1d7d8, 0x1d7e2,
    0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e4f0, 0x1e950, 0x1fbf0,
];

pub(crate) fn decimal(c: char) -> Option<u16> {
    let cp = c as u32;
    DECIMAL_ZEROES.iter().find_map(|zero| cp.checked_sub(*zero)
        .filter(|digit| *digit < 10).map(|digit| digit as u16))
}

// Preserve normal CPython invalid-int messages, bounding reflected input to
// 200 representation characters. Exotic nonprintable Unicode repr differences
// require a dedicated Python 3.12 differential gate before full route parity.
fn invalid_int(value: &str) -> HttpError {
    let quote = if value.contains('\'') && !value.contains('"') { '"' } else { '\'' };
    let mut repr = String::new();
    repr.push(quote);
    for c in value.chars().take(200) {
        use std::fmt::Write;
        match c {
            '\n' => repr.push_str("\\n"),
            '\r' => repr.push_str("\\r"),
            '\t' => repr.push_str("\\t"),
            '\\' => repr.push_str("\\\\"),
            c if c == quote => { repr.push('\\'); repr.push(c); }
            c if c.is_control() || (c.is_whitespace() && c != ' ') => {
                let cp = c as u32;
                if cp <= 0xff { let _ = write!(repr, "\\x{cp:02x}"); }
                else if cp <= 0xffff { let _ = write!(repr, "\\u{cp:04x}"); }
                else { let _ = write!(repr, "\\U{cp:08x}"); }
            }
            c => repr.push(c),
        }
    }
    repr.push(quote);
    let bounded: String = repr.chars().take(200).collect();
    HttpError { status: 400, error: format!("invalid literal for int() with base 10: {bounded}") }
}

/// Python integer syntax and bounded magnitude for existing 1..100 store
/// validators. Preserve parse errors; saturate valid out-of-range integers
/// to +/-101 so the caller can apply its original validation precedence.
pub(crate) fn parse_bounded_python_integer(raw: &str) -> Result<i64, HttpError> {
    let text = raw.trim();
    let (negative, digits) = if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else {
        (false, text.strip_prefix('+').unwrap_or(text))
    };
    let (mut value, mut count, mut after_digit) = (0_u16, 0_usize, false);
    for c in digits.chars() {
        if let Some(digit) = decimal(c) {
            count += 1;
            // Do not need a big integer: the store accepts only 1..100.
            value = (value.saturating_mul(10).saturating_add(digit)).min(101);
            after_digit = true;
        } else if c == '_' && after_digit {
            after_digit = false;
        } else {
            return Err(invalid_int(raw));
        }
    }
    if count == 0 || !after_digit {
        return Err(invalid_int(raw));
    }
    if count > 4300 {
        return Err(HttpError { status: 400, error: format!(
            "Exceeds the limit (4300) for integer string conversion: value has {count} digits; use sys.set_int_max_str_digits() to increase the limit"
        ) });
    }
    Ok(if negative { -i64::from(value) } else { i64::from(value) })
}

/// Legacy claim GET selects the un-decoded path suffix, trims slash
/// delimiters, and accepts positive Python integers without narrowing them
/// to the unrelated phone/secretary 1..100 limit. Out-of-SQLite-range
/// integers fail closed, never alias another stored event.
pub(crate) fn parse_claim_event_path(path: &str) -> Result<i64, HttpError> {
    let absent = || HttpError { status: 404, error: "not found".into() };
    let suffix = path.strip_prefix("/v1/workspace/claims/").ok_or_else(absent)?
        .trim_matches('/');
    if suffix.is_empty() || suffix.contains('/') {
        return Err(absent());
    }
    parse_positive_event_integer(suffix)
}

/// Unlike claim-log GET, legacy preflight passes its complete suffix to
/// int() without stripping slash delimiters or decoding escapes.
pub(crate) fn parse_preflight_event_path(path: &str) -> Result<i64, HttpError> {
    let suffix=path.strip_prefix("/v1/workspace/preflight/").ok_or_else(|| HttpError {
        status: 404,
        error: "not found".into(),
    })?;
    parse_positive_event_integer(suffix)
}

fn parse_positive_event_integer(suffix: &str) -> Result<i64, HttpError> {
    let text = suffix.trim();
    let (negative, digits) = if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else {
        (false, text.strip_prefix('+').unwrap_or(text))
    };
    let (mut value, mut count, mut after_digit) = (Some(0_i64), 0_usize, false);
    for c in digits.chars() {
        if let Some(digit) = decimal(c) {
            count += 1;
            value = value.and_then(|v| v.checked_mul(10)?.checked_add(i64::from(digit)));
            after_digit = true;
        } else if c == '_' && after_digit {
            after_digit = false;
        } else {
            return Err(invalid_int(suffix));
        }
    }
    if count == 0 || !after_digit {
        return Err(invalid_int(suffix));
    }
    if count > 4300 {
        return Err(HttpError { status: 400, error: format!(
            "Exceeds the limit (4300) for integer string conversion: value has {count} digits; use sys.set_int_max_str_digits() to increase the limit"
        ) });
    }
    if negative || value == Some(0) {
        return Err(HttpError { status: 400, error: "event_seq must be a positive integer".into() });
    }
    value.ok_or_else(|| HttpError { status: 503, error: "read service unavailable".into() })
}

/// Legacy HTTP inbox takes the first nonblank channel from parse_qs.
/// Unknown, case-sensitive, or whitespace-containing values are retained
/// as exact source filters. HTTP ignores every other query field.
pub(crate) fn legacy_http_inbox_channel<'a>(pairs: &[(&str, &'a str)]) -> Option<&'a str> {
    pairs.iter().find_map(|(key, value)| (*key == "channel" && !value.is_empty()).then_some(*value))
}

fn parse_limit(raw: &str) -> Result<u16, HttpError> {
    let value = parse_bounded_python_integer(raw)?;
    if !(1..=100).contains(&value) {
        return Err(failure_response(PhoneHistoryFailure::InvalidCursor));
    }
    Ok(value as u16)
}

/// Input is already-decoded query pairs from the future admitted HTTP adapter.
/// Python parse_qs drops blank values and the handler uses the first value.
/// This function grants no authority; read capability must be checked upstream.
pub(crate) fn parse_query(pairs: &[(&str, &str)]) -> Result<PhoneHistoryQuery, HttpError> {
    let first = |key| pairs.iter().find_map(|(name, value)|
        (*name == key && !value.is_empty()).then_some(*value));
    let before = first("before").unwrap_or("");
    let limit = parse_limit(first("limit").unwrap_or("100"))?;
    if before.is_empty() || before.chars().count() > 256 {
        return Err(failure_response(PhoneHistoryFailure::InvalidCursor));
    }
    Ok(PhoneHistoryQuery { before_message_id: before.into(), limit })
}

/// Validate the typed response assembled by the trusted store/enrichment layer.
/// The resolved ID must come from the already-admitted same-owner store lookup,
/// never from an HTTP caller field. Page count is bounded as in the Python store;
/// no new response byte limit, field redaction or custom JSON encoder is added.
/// Existing call_audio enrichment and actual Serde HTTP serialization are
/// outside this unactivated pure contract.
pub(crate) fn bounded_page<M>(
    query: &PhoneHistoryQuery,
    resolved_id: &str,
    page: PhoneHistoryPageEnvelope<M>,
    message_id: impl Fn(&M) -> &str,
) -> Result<PhoneHistoryPageEnvelope<M>, HttpError> {
    let correct_cursor = match page.messages.first() {
        Some(first) => !page.oldest_id.is_empty() && page.oldest_id == message_id(first),
        None => page.oldest_id.is_empty() && !page.has_more,
    };
    if resolved_id.is_empty() || page.conversation_id != resolved_id
        || !(1..=100).contains(&query.limit)
        || page.messages.len() > usize::from(query.limit) || !correct_cursor
    {
        return Err(failure_response(PhoneHistoryFailure::InvalidResponse));
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_decimal_preserves_parse_error_before_store_validation() {
        for (raw, expected) in [("+01", 1), ("2_0", 20), ("١٠", 10), ("-1", -1),
                                ("99999999999999999999999", 101), ("-999", -101), ("0", 0)] {
            assert_eq!(parse_bounded_python_integer(raw).unwrap(), expected);
        }
        assert_eq!(parse_bounded_python_integer("oops").unwrap_err().error,
                   "invalid literal for int() with base 10: 'oops'");
    }

    #[test]
    fn first_nonblank_values_and_defaults_match_parse_qs() {
        let q = parse_query(&[("before", ""), ("before", " msg "), ("before", "other"),
                              ("limit", ""), ("unrelated", "value")]).unwrap();
        assert_eq!(q.before_message_id, " msg ");
        assert_eq!(q.limit, 100);
        assert_eq!(parse_query(&[("before", "m"), ("limit", "3"), ("limit", "9")])
            .unwrap().limit, 3);
    }

    #[test]
    fn python_integer_syntax_and_cursor_bounds() {
        for (raw, expected) in [(" +01 ", 1), ("1_0", 10), ("١٠", 10),
                                ("１００", 100), ("\u{2003}2", 2)] {
            assert_eq!(parse_query(&[("before", "m"), ("limit", raw)]).unwrap().limit,
                       expected);
        }
        for raw in ["0", "-1", "101", "9999999999999999999999999999999999999"] {
            assert_eq!(parse_query(&[("before", "m"), ("limit", raw)]),
                       Err(failure_response(PhoneHistoryFailure::InvalidCursor)));
        }
        assert_eq!(parse_query(&[]), Err(failure_response(PhoneHistoryFailure::InvalidCursor)));
        let long = "я".repeat(257);
        assert_eq!(parse_query(&[("before", &long)]),
                   Err(failure_response(PhoneHistoryFailure::InvalidCursor)));
        let exact = "я".repeat(256);
        assert_eq!(parse_query(&[("before", &exact)]).unwrap().before_message_id, exact);
    }

    #[test]
    fn known_http_errors_are_stable_and_opaque() {
        for (failure, code, message) in [
            (PhoneHistoryFailure::ReadCapabilityDisabled, 403, "read_capability_disabled"),
            (PhoneHistoryFailure::InvalidCursor, 400, "invalid phone history cursor"),
            (PhoneHistoryFailure::ConversationNotFound, 404, "conversation not found"),
            (PhoneHistoryFailure::NotPhone, 400, "phone history requires a phone conversation"),
            (PhoneHistoryFailure::AnchorNotFound, 400, "phone history cursor is not in this conversation"),
        ] {
            assert_eq!(failure_response(failure), HttpError { status: code, error: message.into() });
        }
        assert_eq!(parse_query(&[("before", "m"), ("limit", "oops")]).unwrap_err(),
                   HttpError { status: 400, error: "invalid literal for int() with base 10: 'oops'".into() });
        assert_eq!(parse_query(&[("before", "m"), ("limit", "1__0")]).unwrap_err().status, 400);
        assert_eq!(failure_response(PhoneHistoryFailure::Storage).status, 500);
    }

    #[test]
    fn exact_trusted_page_identity_and_cursor_bounds() {
        let query = parse_query(&[("before", "anchor"), ("limit", "2")]).unwrap();
        let mk = |conversation_id: &str, values: Vec<&str>, oldest_id: &str, has_more| {
            PhoneHistoryPageEnvelope { conversation_id: conversation_id.into(),
                messages: values.into_iter().map(String::from).collect::<Vec<_>>(),
                oldest_id: oldest_id.into(), has_more }
        };
        let page = mk("resolved", vec!["m1", "m2"], "m1", true);
        assert_eq!(bounded_page(&query, "resolved", page.clone(), |m| m.as_str()).unwrap(), page);
        assert!(bounded_page(&query, "resolved", mk("other", vec!["m1"], "m1", false), |m| m.as_str()).is_err());
        assert!(bounded_page(&query, "resolved", mk("resolved", vec!["m1", "m2", "m3"], "m1", false), |m| m.as_str()).is_err());
        assert!(bounded_page(&query, "resolved", mk("resolved", vec!["m1"], "wrong", false), |m| m.as_str()).is_err());
        assert!(bounded_page(&query, "resolved", mk("resolved", vec![], "", true), |m| m.as_str()).is_err());
        assert!(bounded_page(&query, "resolved", mk("resolved", vec![], "", false), |m| m.as_str()).is_ok());
    }
}

#[cfg(test)]
#[test]
fn legacy_claim_event_signed_decimal_path_and_integer_bounds() {
    for (path, expected) in [
        ("/v1/workspace/claims/7", 7),
        ("/v1/workspace/claims//+1_000//", 1000),
        ("/v1/workspace/claims/٠٧", 7),
        ("/v1/workspace/claims/9223372036854775807", i64::MAX),
    ] {
        assert_eq!(parse_claim_event_path(path).unwrap(), expected);
    }
    for (path, status) in [
        ("/v1/workspace/claims/", 404),
        ("/v1/workspace/claims/5/7", 404),
        ("/v1/workspace/claims/0", 400),
        ("/v1/workspace/claims/-7", 400),
        ("/v1/workspace/claims/%37", 400),
        ("/v1/workspace/claims/7_", 400),
        ("/v1/workspace/claims/9223372036854775808", 503),
    ] {
        assert_eq!(parse_claim_event_path(path).unwrap_err().status,status);
    }
}

#[cfg(test)]
#[test]
fn legacy_inbox_channel_first_nonblank_without_normalization() {
    assert_eq!(legacy_http_inbox_channel(&[]), None);
    assert_eq!(legacy_http_inbox_channel(&[("channel",""),("limit","1")]), None);
    assert_eq!(legacy_http_inbox_channel(&[("channel",""),("channel","gmail"),("channel","telegram")]), Some("gmail"));
    assert_eq!(legacy_http_inbox_channel(&[("channel"," gmail ")]), Some(" gmail "));
    assert_eq!(legacy_http_inbox_channel(&[("channel","legacy:unknown")]), Some("legacy:unknown"));
    assert_eq!(legacy_http_inbox_channel(&[("Channel","gmail"),("channel","MAIL")]), Some("MAIL"));
}

#[cfg(test)]
#[test]
fn legacy_preflight_event_path_does_not_trim_slash_or_unquote() {
    assert_eq!(parse_preflight_event_path("/v1/workspace/preflight/+1_000").unwrap(),1000);
    assert_eq!(parse_preflight_event_path("/v1/workspace/preflight/٠١").unwrap(),1);
    for path in ["/v1/workspace/preflight/1/","/v1/workspace/preflight//1",
        "/v1/workspace/preflight/%31","/v1/workspace/preflight/0","/v1/workspace/preflight/"] {
        assert_eq!(parse_preflight_event_path(path).unwrap_err().status,400);
    }
}
