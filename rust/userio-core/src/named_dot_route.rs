//! Source-only projection of the optional #220 named incoming Dot relation.
//! The caller/roster/map input is projected metadata, not trusted host
//! admission. No configuration read, phone effect, registry getter, QA grant,
//! owner authority, redial mutation or launch. The actual host-only socket
//! issuer, private map custody and native voice bridge remain unavailable.
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MapInput<'a> {
    Disabled,
    Unavailable,
    Present(&'a str),
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct MissingActualHostAdmission;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum IncomingPlan {
    Primary,
    OrdinaryGuest,
    NamedGuest {
        roster_index: usize,
        missing_host_admission: MissingActualHostAdmission,
        skip_qa_promotion: bool,
        remember_redial: bool,
        use_owner_keys: bool,
    },
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RouteError {
    Unavailable,
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}')
}
fn canonical_digits(s: &str) -> bool {
    (8..=15).contains(&s.len())
        && matches!(s.as_bytes().first(), Some(b'1'..=b'9'))
        && s.bytes().all(|b| b.is_ascii_digit())
}
fn normalized_digits(raw: &str) -> Result<String, RouteError> {
    // Legacy Python re.sub(\D) accepts Unicode decimal digits. The actual
    // named-guest gate is ASCII-only; refuse unsupported non-ASCII numeric
    // owner input instead of misclassifying it as a different caller.
    if raw.chars().any(|c| !c.is_ascii() && c.is_numeric()) {
        return Err(RouteError::Unavailable);
    }
    let mut digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    if digits.len() == 11 && digits.starts_with('8') {
        digits.replace_range(..1, "7");
    }
    Ok(digits)
}
fn raw_guest_phone(raw: &str) -> bool {
    let tail = raw.strip_prefix('+').unwrap_or(raw);
    !tail.is_empty()
        && tail
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b' ' | b'(' | b')' | b'-'))
}
struct DotRow<'a> {
    name: &'a str,
    host: &'a str,
    request: Option<u16>,
    sound: Option<u16>,
}
// Parse the ASCII subset of Python int used by dots(). Valid integers outside
// the bridge-port range still retain their roster/name slot: an invalid
// selected port cannot route, and duplicate names must still be detected.
fn port(raw: &str) -> Result<Option<Option<u16>>, RouteError> {
    if raw.chars().any(|c| !c.is_ascii() && c.is_numeric()) {
        return Err(RouteError::Unavailable);
    }
    let (negative, digits) = if let Some(s) = raw.strip_prefix('-') {
        (true, s)
    } else {
        (false, raw.strip_prefix('+').unwrap_or(raw))
    };
    let bytes = digits.as_bytes();
    if bytes.is_empty()
        || !bytes[0].is_ascii_digit()
        || !bytes[bytes.len() - 1].is_ascii_digit()
        || bytes.iter().enumerate().any(|(i, b)| {
            !b.is_ascii_digit()
                && !(*b == b'_'
                    && i > 0
                    && i + 1 < bytes.len()
                    && bytes[i - 1].is_ascii_digit()
                    && bytes[i + 1].is_ascii_digit())
        })
    {
        return Ok(None); // legacy catches ValueError and skips malformed entry
    }
    let count = bytes.iter().filter(|b| b.is_ascii_digit()).count();
    if count > 4300 {
        return Err(RouteError::Unavailable);
    }
    let value = bytes
        .iter()
        .filter(|b| b.is_ascii_digit())
        .try_fold(0u16, |v, b| {
            v.checked_mul(10)?.checked_add(u16::from(*b - b'0'))
        });
    Ok(Some(if negative { None } else { value }))
}
fn split_words(s: &str) -> Vec<&str> {
    s.split(python_space).filter(|v| !v.is_empty()).collect()
}
fn parse_roster(raw: &str) -> Result<Vec<DotRow<'_>>, RouteError> {
    let mut rows = Vec::new();
    for entry in raw.split(';') {
        let words = split_words(entry);
        let [name, _whom, address] = words.as_slice() else {
            continue;
        };
        let address: Vec<_> = address.split(':').collect();
        let [host, req, snd] = address.as_slice() else {
            continue;
        };
        let Some(request) = port(req)? else { continue };
        let Some(sound) = port(snd)? else { continue };
        rows.push(DotRow {
            name,
            host,
            request,
            sound,
        });
    }
    Ok(rows)
}
fn map_name<'a>(map: &'a str, caller: &str) -> Result<Option<&'a str>, RouteError> {
    let mut seen = HashSet::new();
    let mut selected = None;
    // Python splitlines also recognizes these separators. Blank CR/LF
    // fragments are skipped; no normalization of nonblank names.
    for line in map.split(|c| {
        matches!(
            c,
            '\n' | '\r'
                | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        )
    }) {
        let words = split_words(line);
        if words.is_empty() {
            continue;
        }
        let [number, name] = words.as_slice() else {
            return Err(RouteError::Unavailable);
        };
        if !canonical_digits(number)
            || (number.len() == 11 && number.starts_with('8'))
            || *name == "on"
            || !seen.insert(*number)
        {
            return Err(RouteError::Unavailable);
        }
        if *number == caller {
            selected = Some(*name);
        }
    }
    Ok(selected)
}
/// The host-only flag here is a projected legacy condition, not an actual
/// socket admission or a reusable grant. Even a NamedGuest result is only a
/// candidate ordinal. No public consumer or executable endpoint is exposed.
pub(crate) fn project_incoming(
    caller: &str,
    expected: &str,
    observed_host_only: bool,
    map: MapInput<'_>,
    roster: &str,
    primary_switch: Option<&str>,
) -> Result<IncomingPlan, RouteError> {
    let expected = normalized_digits(expected)?;
    let digits = normalized_digits(caller)?;
    if expected.len() >= 8 && expected == digits {
        return Ok(IncomingPlan::Primary);
    }
    if !observed_host_only || !raw_guest_phone(caller) || !canonical_digits(&digits) {
        return Ok(IncomingPlan::OrdinaryGuest);
    }
    let map = match map {
        MapInput::Disabled => return Ok(IncomingPlan::OrdinaryGuest),
        MapInput::Unavailable => return Err(RouteError::Unavailable),
        MapInput::Present(map) => map,
    };
    let Some(name) = map_name(map, &digits)? else {
        return Ok(IncomingPlan::OrdinaryGuest);
    };
    let registered = parse_roster(roster)?;
    let mut matches = registered
        .iter()
        .enumerate()
        .filter(|(_, r)| r.name == name);
    let Some((index, selected)) = matches.next() else {
        return Err(RouteError::Unavailable);
    };
    if matches.next().is_some() {
        return Err(RouteError::Unavailable);
    }
    let primary = primary_switch
        .map(|s| s.trim_matches(python_space))
        .and_then(|name| registered.iter().find(|r| name == "on" || r.name == name));
    if primary.is_some_and(|r| r.name == selected.name) {
        return Err(RouteError::Unavailable);
    }
    let (Some(request), Some(sound)) = (selected.request, selected.sound) else {
        return Err(RouteError::Unavailable);
    };
    if request == 0
        || sound == 0
        || request == sound
        || registered.iter().enumerate().any(|(i, row)| {
            i != index
                && row.host == selected.host
                && [row.request, row.sound]
                    .into_iter()
                    .flatten()
                    .any(|port| port == request || port == sound)
        })
    {
        return Err(RouteError::Unavailable);
    }
    Ok(IncomingPlan::NamedGuest {
        roster_index: index,
        missing_host_admission: MissingActualHostAdmission,
        skip_qa_promotion: true,
        remember_redial: false,
        use_owner_keys: false,
    })
}
#[cfg(test)]
#[path = "named_dot_route_tests.rs"]
mod tests;
