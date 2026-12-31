//! Exact raw HTTP/1 wire parsing and bounded prefix framing; no socket custody.
use super::{
    analysis_policy_write_target, draft_approve_target, draft_patch_target, local_read_target,
    personal_send_target, secretary_deep_target, secretary_progress_target,
    secretary_triage_target, workspace_claim_route, BodyPolicy, RawHeadError, RawRequestHead,
    MAX_HEADERS, MAX_HEAD_BYTES, MAX_LINE_BYTES, MAX_PASSWORD_LOGIN_BODY, MAX_PRIMARY_MCP_BODY,
    MCP_SINGLETON_HEADERS,
};
use std::{io, ops::Range};

fn span(raw: &str, part: &str) -> Result<Range<usize>, RawHeadError> {
    let start = (part.as_ptr() as usize)
        .checked_sub(raw.as_ptr() as usize)
        .ok_or(RawHeadError::Malformed)?;
    let end = start
        .checked_add(part.len())
        .ok_or(RawHeadError::Malformed)?;
    if raw.get(start..end) != Some(part) {
        return Err(RawHeadError::Malformed);
    }
    Ok(start..end)
}

fn complete_end(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
}

pub(super) fn parse_head(
    bytes: Vec<u8>,
    expected_host: &str,
) -> Result<RawRequestHead, RawHeadError> {
    parse_head_for(bytes, expected_host, BodyPolicy::Empty).map(|(head, _)| head)
}

pub(super) fn parse_head_for(
    bytes: Vec<u8>,
    expected_host: &str,
    policy: BodyPolicy,
) -> Result<(RawRequestHead, usize), RawHeadError> {
    use RawHeadError::*;
    if bytes.len() > MAX_HEAD_BYTES {
        return Err(TooLarge);
    }
    let end = complete_end(&bytes).ok_or(Malformed)?;
    if end != bytes.len() {
        return Err(TrailingBytes);
    }
    // Never use a lossy conversion, accept obs-text, or reconstruct text
    // from a normalized parser representation.
    if !bytes.is_ascii() {
        return Err(Malformed);
    }
    let raw = String::from_utf8(bytes).map_err(|_| Malformed)?;
    let (method, target, headers, body_len) = {
        let mut storage = [httparse::EMPTY_HEADER; MAX_HEADERS];
        let mut parsed = httparse::Request::new(&mut storage);
        match parsed.parse(raw.as_bytes()) {
            Ok(httparse::Status::Complete(n)) if n == raw.len() => {}
            Err(httparse::Error::TooManyHeaders) => return Err(TooLarge),
            _ => return Err(Malformed),
        }

        // Strict CRLF lines, no obsolete folding, bare CR/LF, empty interior
        // line, or ambiguous request line. Cross-check every occurrence with
        // httparse's parsed name/value, never use its trimmed auth value.
        let head = raw.strip_suffix("\r\n\r\n").ok_or(Malformed)?;
        let mut lines = head.split("\r\n");
        let first = lines.next().ok_or(Malformed)?;
        if first.len().saturating_add(2) > MAX_LINE_BYTES {
            return Err(TooLarge);
        }
        let mut fields = first.split(' ');
        let method = fields.next().filter(|v| !v.is_empty()).ok_or(Malformed)?;
        let target = fields.next().filter(|v| !v.is_empty()).ok_or(Malformed)?;
        let version = match fields.next() {
            Some("HTTP/1.0") => 0,
            Some("HTTP/1.1") => 1,
            _ => return Err(Malformed),
        };
        if fields.next().is_some()
            || parsed.method != Some(method)
            || parsed.path != Some(target)
            || parsed.version != Some(version)
        {
            return Err(Malformed);
        }
        match policy {
            BodyPolicy::PrimaryMcp if method != "POST" || target != "/mcp" => {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::PasswordLogin if method != "POST" || target != "/auth/login" => {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::WebSessionLogin if method != "POST" || target != "/auth/session" => {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::WorkspaceClaim
                if method != "POST" || workspace_claim_route(target).is_none() =>
            {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::PassiveTelegram if method != "POST" || target != "/v1/messages" => {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::ContextPreferenceWrite
                if method != "POST" || target != "/v1/preferences/context" =>
            {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::AiSettingsPublic
                if method != "POST"
                    || !matches!(target, "/v1/ai-settings" | "/v1/ai-settings/reset") =>
            {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::PreferencesWrite
                if method != "POST"
                    || !matches!(
                        target,
                        "/v1/preferences/capabilities"
                            | "/v1/preferences/send"
                            | "/v1/preferences/reading"
                            | "/v1/preferences/ai"
                    ) =>
            {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::WorkspaceAutomaticTriage
                if method != "POST" || target != "/v1/workspace/triage" =>
            {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::SecretaryProgress
                if method != "POST" || !secretary_progress_target(target) =>
            {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::SecretaryTriage if method != "POST" || !secretary_triage_target(target) => {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::SecretaryDeep if method != "POST" || !secretary_deep_target(target) => {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::AnalysisPolicyWrite
                if method != "POST" || !analysis_policy_write_target(target) =>
            {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::ConversationAccountPin
                if method != "POST" || target != "/v1/conversations/set-account" =>
            {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::AutoReplyRules
                if method != "POST"
                    || !matches!(target, "/v1/auto-replies" | "/v1/auto-replies/preview") =>
            {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::DraftPatch if method != "PATCH" || !draft_patch_target(target) => {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::LocalConversationCreate
                if method != "POST" || target != "/v1/conversations" =>
            {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::MessagesPrepare if method != "POST" || target != "/v1/messages/prepare" => {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::LocalRead if method != "POST" || !local_read_target(target) => {
                return Err(UnsupportedRoute)
            }
            BodyPolicy::PersonalSend if method != "POST" || !personal_send_target(target) => {
                return Err(UnsupportedRoute)
            }
            _ => {}
        }
        let mut header_spans = Vec::with_capacity(parsed.headers.len());
        let mut host = None;
        let mut authorization_seen = false;
        let mut body_len = None;
        let mut mcp_headers_seen = [false; MCP_SINGLETON_HEADERS.len()];
        for parsed_header in parsed.headers.iter() {
            let line = lines.next().ok_or(Malformed)?;
            if line.len().saturating_add(2) > MAX_LINE_BYTES {
                return Err(TooLarge);
            }
            if line.is_empty() || line.starts_with([' ', '\t']) || line.contains(['\r', '\n']) {
                return Err(Malformed);
            }
            let (name, value) = line.split_once(':').ok_or(Malformed)?;
            // Python's legacy http.client strips only leading SP/HTAB.
            // Retain every trailing SP/HTAB byte. httparse deliberately
            // trims trailing OWS, so compare solely for syntax/span parity.
            let exact_value = value.trim_start_matches([' ', '\t']);
            let normalized = exact_value.trim_end_matches([' ', '\t']);
            if name != parsed_header.name
                || normalized.as_bytes() != parsed_header.value
                || exact_value
                    .bytes()
                    .any(|b| b != b'\t' && !(b' '..=b'~').contains(&b))
            {
                return Err(Malformed);
            }
            if name.eq_ignore_ascii_case("host") {
                if host.replace(exact_value).is_some() {
                    return Err(NotLocal);
                }
            } else if name.eq_ignore_ascii_case("authorization") {
                if authorization_seen {
                    return Err(AmbiguousAuthorization);
                }
                authorization_seen = true;
            } else if name.eq_ignore_ascii_case("content-length") {
                if body_len.is_some() {
                    return Err(UnsupportedBody);
                }
                body_len = Some(match policy {
                    BodyPolicy::Empty if normalized == "0" => 0,
                    BodyPolicy::PersonalSend
                        if normalized == "0" && draft_approve_target(target) =>
                    {
                        0
                    }
                    BodyPolicy::PrimaryMcp
                    | BodyPolicy::PasswordLogin
                    | BodyPolicy::WebSessionLogin
                    | BodyPolicy::WorkspaceClaim
                    | BodyPolicy::PassiveTelegram
                    | BodyPolicy::PreferencesWrite
                    | BodyPolicy::ContextPreferenceWrite
                    | BodyPolicy::AiSettingsPublic
                    | BodyPolicy::AutoReplyRules
                    | BodyPolicy::ConversationAccountPin
                    | BodyPolicy::AnalysisPolicyWrite
                    | BodyPolicy::SecretaryDeep
                    | BodyPolicy::SecretaryTriage
                    | BodyPolicy::WorkspaceAutomaticTriage
                    | BodyPolicy::SecretaryProgress
                    | BodyPolicy::DraftPatch
                    | BodyPolicy::MessagesPrepare
                    | BodyPolicy::LocalConversationCreate
                    | BodyPolicy::PersonalSend
                    | BodyPolicy::LocalRead
                        if !normalized.is_empty()
                            && normalized.bytes().all(|byte| byte.is_ascii_digit()) =>
                    {
                        normalized
                            .parse::<usize>()
                            .ok()
                            .filter(|length| {
                                (1..=if matches!(
                                    policy,
                                    BodyPolicy::PrimaryMcp
                                        | BodyPolicy::PassiveTelegram
                                        | BodyPolicy::DraftPatch
                                        | BodyPolicy::MessagesPrepare
                                        | BodyPolicy::LocalConversationCreate
                                        | BodyPolicy::PersonalSend
                                        | BodyPolicy::WorkspaceAutomaticTriage
                                        | BodyPolicy::SecretaryProgress
                                        | BodyPolicy::ContextPreferenceWrite
                                ) {
                                    MAX_PRIMARY_MCP_BODY
                                } else {
                                    MAX_PASSWORD_LOGIN_BODY
                                })
                                    .contains(length)
                            })
                            .ok_or(UnsupportedBody)?
                    }
                    _ => return Err(UnsupportedBody),
                });
            } else if name.eq_ignore_ascii_case("transfer-encoding")
                || name.eq_ignore_ascii_case("expect")
                || name.eq_ignore_ascii_case("upgrade")
            {
                return Err(UnsupportedBody);
            }
            if policy != BodyPolicy::Empty {
                if let Some(index) = MCP_SINGLETON_HEADERS
                    .iter()
                    .position(|known| name.eq_ignore_ascii_case(known))
                {
                    if std::mem::replace(&mut mcp_headers_seen[index], true) {
                        return Err(AmbiguousMcpHeader);
                    }
                }
            }
            header_spans.push((span(&raw, name)?, span(&raw, exact_value)?));
        }
        if lines.next().is_some() {
            return Err(Malformed);
        }
        if host != Some(expected_host) {
            return Err(NotLocal);
        }
        let body_len = match (policy, body_len) {
            (BodyPolicy::Empty, None) => 0,
            (BodyPolicy::PersonalSend, None) if draft_approve_target(target) => 0,
            (_, Some(length)) => length,
            (
                BodyPolicy::PrimaryMcp
                | BodyPolicy::PasswordLogin
                | BodyPolicy::WebSessionLogin
                | BodyPolicy::WorkspaceClaim
                | BodyPolicy::PassiveTelegram
                | BodyPolicy::PreferencesWrite
                | BodyPolicy::ContextPreferenceWrite
                | BodyPolicy::AiSettingsPublic
                | BodyPolicy::AutoReplyRules
                | BodyPolicy::ConversationAccountPin
                | BodyPolicy::AnalysisPolicyWrite
                | BodyPolicy::SecretaryDeep
                | BodyPolicy::SecretaryTriage
                | BodyPolicy::WorkspaceAutomaticTriage
                | BodyPolicy::SecretaryProgress
                | BodyPolicy::DraftPatch
                | BodyPolicy::MessagesPrepare
                | BodyPolicy::LocalConversationCreate
                | BodyPolicy::PersonalSend
                | BodyPolicy::LocalRead,
                None,
            ) => return Err(UnsupportedBody),
        };
        (
            span(&raw, method)?,
            span(&raw, target)?,
            header_spans,
            body_len,
        )
    };
    Ok((
        RawRequestHead {
            raw,
            method,
            target,
            headers,
        },
        body_len,
    ))
}

pub(super) fn read_error(error: io::Error) -> RawHeadError {
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => RawHeadError::Deadline,
        _ => RawHeadError::Io,
    }
}

// Read only until the first complete head. When the same bounded socket read
// already consumed body bytes, keep them exactly instead of dropping them.
pub(super) fn read_head_prefix(
    read: &mut impl FnMut(&mut [u8]) -> io::Result<usize>,
) -> Result<(Vec<u8>, Vec<u8>), RawHeadError> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if bytes.len() >= MAX_HEAD_BYTES {
            return Err(RawHeadError::TooLarge);
        }
        let remaining = (MAX_HEAD_BYTES + 1 - bytes.len()).min(chunk.len());
        let n = read(&mut chunk[..remaining]).map_err(read_error)?;
        if n == 0 || n > remaining {
            return Err(RawHeadError::Malformed);
        }
        let scan_from = bytes.len().saturating_sub(3);
        bytes.extend_from_slice(&chunk[..n]);
        if let Some(end) = complete_end(&bytes[scan_from..]) {
            let end = scan_from + end;
            if end > MAX_HEAD_BYTES {
                return Err(RawHeadError::TooLarge);
            }
            let prefix = bytes.split_off(end);
            return Ok((bytes, prefix));
        }
        if bytes.len() > MAX_HEAD_BYTES {
            return Err(RawHeadError::TooLarge);
        }
    }
}

pub(super) fn read_head(
    mut read: impl FnMut(&mut [u8]) -> io::Result<usize>,
) -> Result<Vec<u8>, RawHeadError> {
    let (head, prefix) = read_head_prefix(&mut read)?;
    bodyless_head(head, prefix)
}

pub(super) fn bodyless_head(head: Vec<u8>, prefix: Vec<u8>) -> Result<Vec<u8>, RawHeadError> {
    // Preserve the existing metadata receiver's strict zero-body framing.
    if head.len().saturating_add(prefix.len()) > MAX_HEAD_BYTES {
        return Err(RawHeadError::TooLarge);
    }
    if !prefix.is_empty() {
        return Err(RawHeadError::TrailingBytes);
    }
    Ok(head)
}
