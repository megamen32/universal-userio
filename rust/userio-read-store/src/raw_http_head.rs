//! Production-capable raw HTTP/1 head boundary for future configured metadata.
//! The existing tiny_http and httparse parsers trim trailing header OWS.
//! Use maintained httparse only for syntax and complete-head validation; the
//! original CRLF wire spans provide exact credential text. No route or
//! listener activates this module until its native/security review.
use std::{
    io::{self, Read},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    ops::Range,
    time::{Duration, Instant},
};

// Conservative aggregate ceiling, no expansion of the legacy 65536-byte
// line/100-header limits. Only one bodyless request per connection.
const MAX_HEAD_BYTES: usize = 65_536;
const MAX_LINE_BYTES: usize = 65_536;
const MAX_HEADERS: usize = 100;
const HEAD_DEADLINE: Duration = Duration::from_secs(2);

#[derive(Debug, Eq, PartialEq)]
pub(super) enum RawHeadError {
    NotLocal,
    TooLarge,
    Malformed,
    AmbiguousAuthorization,
    UnsupportedBody,
    TrailingBytes,
    Deadline,
    Io,
}

/// Original ASCII bytes retained once. Private spans contain no decoded or
/// copied credential values; no Debug/serialization. Only actual transport
/// or private synthetic parser fixtures can construct this observation.
pub(super) struct RawRequestHead {
    raw: String,
    method: Range<usize>,
    target: Range<usize>,
    headers: Vec<(Range<usize>, Range<usize>)>,
}

impl RawRequestHead {
    pub(super) fn method(&self) -> &str {
        &self.raw[self.method.clone()]
    }

    pub(super) fn raw_target(&self) -> &str {
        &self.raw[self.target.clone()]
    }

    pub(super) fn header_pairs(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.headers
            .iter()
            .map(|(name, value)| (&self.raw[name.clone()], &self.raw[value.clone()]))
    }
}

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

fn parse_head(bytes: Vec<u8>, expected_host: &str) -> Result<RawRequestHead, RawHeadError> {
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
    let (method, target, headers) = {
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
        let mut header_spans = Vec::with_capacity(parsed.headers.len());
        let mut host = None;
        let mut authorization_seen = false;
        let mut length_seen = false;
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
                if length_seen || normalized != "0" {
                    return Err(UnsupportedBody);
                }
                length_seen = true;
            } else if name.eq_ignore_ascii_case("transfer-encoding")
                || name.eq_ignore_ascii_case("expect")
                || name.eq_ignore_ascii_case("upgrade")
            {
                return Err(UnsupportedBody);
            }
            header_spans.push((span(&raw, name)?, span(&raw, exact_value)?));
        }
        if lines.next().is_some() {
            return Err(Malformed);
        }
        if host != Some(expected_host) {
            return Err(NotLocal);
        }
        (span(&raw, method)?, span(&raw, target)?, header_spans)
    };
    Ok(RawRequestHead {
        raw,
        method,
        target,
        headers,
    })
}

fn read_head(
    mut read: impl FnMut(&mut [u8]) -> io::Result<usize>,
) -> Result<Vec<u8>, RawHeadError> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if bytes.len() >= MAX_HEAD_BYTES {
            return Err(RawHeadError::TooLarge);
        }
        let remaining = (MAX_HEAD_BYTES + 1 - bytes.len()).min(chunk.len());
        let n = read(&mut chunk[..remaining]).map_err(|e| match e.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => RawHeadError::Deadline,
            _ => RawHeadError::Io,
        })?;
        if n == 0 || n > remaining {
            return Err(RawHeadError::Malformed);
        }
        let scan_from = bytes.len().saturating_sub(3);
        bytes.extend_from_slice(&chunk[..n]);
        if bytes.len() > MAX_HEAD_BYTES {
            return Err(RawHeadError::TooLarge);
        }
        if let Some(end) = complete_end(&bytes[scan_from..]) {
            if scan_from + end != bytes.len() {
                return Err(RawHeadError::TrailingBytes);
            }
            return Ok(bytes);
        }
    }
}

/// Actual TCP custody boundary, not a caller-supplied peer/Host assertion.
/// Source-only until native review. Future receiver must close the stream
/// after one response, never reuse or read a body, including any subsequent
/// pipelined bytes not already observed in this bounded head read.
pub(super) fn receive_configured_raw_request(
    stream: &mut TcpStream,
) -> Result<RawRequestHead, RawHeadError> {
    let local = stream.local_addr().map_err(|_| RawHeadError::Io)?;
    let peer = stream.peer_addr().map_err(|_| RawHeadError::Io)?;
    let SocketAddr::V4(local) = local else {
        return Err(RawHeadError::NotLocal);
    };
    if *local.ip() != Ipv4Addr::LOCALHOST || local.port() == 0 || !peer.ip().is_loopback() {
        return Err(RawHeadError::NotLocal);
    }
    let deadline = Instant::now() + HEAD_DEADLINE;
    let bytes = read_head(|buf| {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|value| !value.is_zero())
            .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))?;
        stream.set_read_timeout(Some(remaining))?;
        stream.read(buf)
    })?;
    if Instant::now() >= deadline {
        return Err(RawHeadError::Deadline);
    }
    parse_head(bytes, &local.to_string())
}

// Fixture-only parser entry; production callers must supply actual TCP custody.
#[cfg(test)]
pub(super) fn parse_fixture_head(
    bytes: Vec<u8>,
    expected_host: &str,
) -> Result<RawRequestHead, RawHeadError> {
    parse_head(bytes, expected_host)
}

#[cfg(test)]
#[path = "raw_http_head_tests.rs"]
mod tests;
