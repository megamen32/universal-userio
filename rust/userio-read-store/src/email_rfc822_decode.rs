//! RFC822 read-row decoder for an already bound IMAP read port.
//!
//! MIME structure and parameter extraction use the pinned mailparse crate.
//! This adapter preserves the existing SDK's first-plain-part, UTF-8 byte
//! replacement, attachment-display and date semantics. It has no provider,
//! filesystem, account selection, attachment download or import cursor effect.
use crate::email_imap_read::EmailRfc822Decoder;
use base64::{
    alphabet,
    engine::{
        general_purpose::GeneralPurpose, general_purpose::GeneralPurposeConfig, DecodePaddingMode,
    },
    Engine,
};
use mailparse::{
    addrparse_header, body::Body, parse_content_disposition, parse_content_type, parse_mail,
    MailAddr, MailHeaderMap, MailParseError, ParsedMail,
};
use time::{Date, Month, Time, UtcOffset};
use userio_core::native_email_read::{AttachmentDisplay, EmailHistoryRow};

/// Native decoder for the existing fixed read orchestration. Parse errors
/// remain explicit; this is not a storage/import acknowledgement.
#[derive(Default)]
pub struct NativeRfc822Decoder;

impl EmailRfc822Decoder for NativeRfc822Decoder {
    type Error = MailParseError;

    fn decode(&mut self, uid: u32, raw: &[u8]) -> Result<EmailHistoryRow<String>, Self::Error> {
        let mail = parse_mail(raw)?;
        let mut body = String::new();
        let mut attachments = Vec::new();
        if !mail.subparts.is_empty() || content_type(&mail) == "message/rfc822" {
            walk(&mail, &mut body, &mut attachments, 0)?;
        } else if content_type(&mail) == "text/plain" {
            // The legacy nonmultipart path does not consider a filename.
            body = String::from_utf8_lossy(&decoded_bytes(&mail)?).into_owned();
        }
        let sender = mail
            .headers
            .get_first_header("From")
            .and_then(|header| {
                let addresses = addrparse_header(header).ok()?;
                match addresses.first()? {
                    MailAddr::Single(single) => Some(single.addr.clone()),
                    MailAddr::Group(group) => group.addrs.first().map(|single| single.addr.clone()),
                }
            })
            .unwrap_or_default();
        let replies = mail.headers.get_all_headers("In-Reply-To");
        let reply_to_message_id = if replies.len() == 1 {
            lexical_id(&String::from_utf8_lossy(replies[0].get_value_raw()))
        } else {
            None
        };
        Ok(EmailHistoryRow {
            uid,
            sender,
            body,
            // Do not decode encoded words into provider message IDs. The
            // original lexical message ID is checked by the common projection.
            message_id: raw_header(&mail, "Message-ID").unwrap_or_default(),
            reply_to_message_id,
            date: raw_header(&mail, "Date").as_deref().and_then(legacy_date),
            attachments,
        })
    }
}

fn raw_header(mail: &ParsedMail<'_>, key: &str) -> Option<String> {
    mail.headers
        .get_first_header(key)
        .map(|header| String::from_utf8_lossy(header.get_value_raw()).into_owned())
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

fn lexical_id(value: &str) -> Option<String> {
    if value.chars().count() > 998 {
        return None;
    }
    let value = value.trim_matches(python_space);
    let inside = value.strip_prefix('<')?.strip_suffix('>')?;
    if inside.is_empty()
        || inside
            .chars()
            .any(|c| matches!(c, '<' | '>') || python_space(c))
    {
        return None;
    }
    Some(value.to_owned())
}

fn content_type<'a>(mail: &'a ParsedMail<'_>) -> &'a str {
    let candidate = mail.ctype.mimetype.as_str();
    if candidate.split('/').count() == 2 {
        candidate
    } else {
        "text/plain"
    }
}

/// The legacy compat32 parameter list retains the first ordinary duplicate.
/// mailparse's BTreeMap retains the last; select the first plain parameter
/// before handing its value to the same pinned parser for unquoting. Extended
/// RFC2231 parameters remain with mailparse, including its continuation logic.
fn first_ordinary_parameter(header: &str, name: &str) -> Option<String> {
    let (mut quoted, mut escaped) = (false, false);
    let mut segments = header.split(|c| {
        if escaped {
            escaped = false;
            return false;
        }
        if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        }
        c == ';' && !quoted
    });
    segments.next(); // initial MIME type/disposition, not a parameter
    for segment in segments {
        let parameter = segment.split_once('=');
        let key = parameter.map_or(segment, |(key, _)| key);
        if !key.trim_matches(python_space).eq_ignore_ascii_case(name) {
            continue;
        }
        if parameter.is_none() {
            return Some(String::new()); // legacy bare parameter is empty
        }
        // Exactly one recognized plain parameter; an empty first value
        // must not fall through to a later duplicate or the Content-Type.
        return Some(
            parse_content_disposition(&format!("attachment;{segment}"))
                .params
                .remove(name)
                .unwrap_or_default(),
        );
    }
    None
}

fn filename(mail: &ParsedMail<'_>) -> Option<String> {
    // compat32 does not decode RFC2047 words in ordinary filename
    // parameters; mailparse still performs the RFC2231 parameter decoding.
    let disposition = raw_header(mail, "Content-Disposition").and_then(|header| {
        first_ordinary_parameter(&header, "filename").or_else(|| {
            parse_content_disposition(&header).params.remove("filename")
        })
    });
    disposition
        .or_else(|| {
            raw_header(mail, "Content-Type").and_then(|header| {
                first_ordinary_parameter(&header, "name").or_else(|| {
                    parse_content_type(&header).params.remove("name")
                })
            })
        })
        .map(|value| value.trim_matches(python_space).to_owned())
        .filter(|value| !value.is_empty())
}

fn decoded_bytes(mail: &ParsedMail<'_>) -> Result<Vec<u8>, MailParseError> {
    // Preserve legacy byte-based MIME decoding rather than using the declared
    // charset. Python compat32 Base64 parsing accepts missing padding,
    // ignores nonalphabet characters and returns raw bytes on irrecoverable
    // length defects. Use the existing base64 implementation for that fallback.
    match mail.get_body_encoded() {
        Body::Base64(encoded) => {
            if let Ok(bytes) = encoded.get_decoded() {
                return Ok(bytes);
            }
            let raw = encoded.get_raw();
            let clean: Vec<u8> = raw
                .iter()
                .copied()
                .filter(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'+' | b'/' | b'='))
                .collect();
            let engine = GeneralPurpose::new(
                &alphabet::STANDARD,
                GeneralPurposeConfig::new()
                    .with_decode_padding_mode(DecodePaddingMode::Indifferent)
                    .with_decode_allow_trailing_bits(true),
            );
            Ok(engine.decode(&clean).unwrap_or_else(|_| raw.to_vec()))
        }
        _ => mail.get_body_raw(),
    }
}

fn walk(
    mail: &ParsedMail<'_>,
    body: &mut String,
    attachments: &mut Vec<AttachmentDisplay>,
    embedded: usize,
) -> Result<(), MailParseError> {
    let mime = content_type(mail);
    if let Some(filename) = filename(mail) {
        attachments.push(AttachmentDisplay {
            filename,
            media_type: mime.to_owned(),
        });
    } else if mime == "text/plain" && body.is_empty() {
        *body = String::from_utf8_lossy(&decoded_bytes(mail)?).into_owned();
    }
    for child in &mail.subparts {
        walk(child, body, attachments, embedded)?;
    }
    // mailparse traverses multipart children but exposes attached messages as
    // bytes. Process nested RFC822 parts in the same parser; keep a bounded
    // embedded-message traversal and fail explicitly if it cannot complete.
    if mime == "message/rfc822" && mail.subparts.is_empty() {
        if embedded >= 100 {
            return Err(MailParseError::Generic("embedded RFC822 traversal limit"));
        }
        let raw = decoded_bytes(mail)?;
        let nested = parse_mail(&raw)?;
        walk(&nested, body, attachments, embedded + 1)?;
    }
    Ok(())
}

fn month_name(value: &str) -> Option<Month> {
    Some(match value.to_ascii_lowercase().as_str() {
        "jan" | "january" => Month::January,
        "feb" | "february" => Month::February,
        "mar" | "march" => Month::March,
        "apr" | "april" => Month::April,
        "may" => Month::May,
        "jun" | "june" => Month::June,
        "jul" | "july" => Month::July,
        "aug" | "august" => Month::August,
        "sep" | "september" => Month::September,
        "oct" | "october" => Month::October,
        "nov" | "november" => Month::November,
        "dec" | "december" => Month::December,
        _ => return None,
    })
}

fn zone_seconds(value: &str) -> Result<Option<i32>, ()> {
    let zone = value.to_ascii_uppercase();
    let offset: i32 = match zone.as_str() {
        "UT" | "UTC" | "GMT" | "Z" => 0,
        "AST" | "EDT" => -400,
        "ADT" => -300,
        "EST" | "CDT" => -500,
        "CST" | "MDT" => -600,
        "MST" | "PDT" => -700,
        "PST" => -800,
        _ => match zone.parse() {
            Ok(offset) => offset,
            Err(_) => return Ok(None),
        },
    };
    if offset == 0 && zone.starts_with('-') {
        return Ok(None);
    }
    let absolute = offset.checked_abs().ok_or(())?;
    let seconds = (absolute / 100)
        .checked_mul(3600)
        .ok_or(())?
        .checked_add((absolute % 100) * 60)
        .ok_or(())?;
    Ok(Some(seconds * offset.signum()))
}

/// Date normalization for the legacy email.utils parsedate_to_datetime
/// representation. Keep unknown/-0000 zones naive. Use time's calendar,
/// clock and UTC offset types for validity; never infer a missing zone.
fn legacy_date(header: &str) -> Option<String> {
    let mut fields: Vec<&str> = header.split_whitespace().collect();
    let first = *fields.first()?;
    let weekday = first.to_ascii_lowercase();
    if first.ends_with(',')
        || matches!(
            weekday.as_str(),
            "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun"
        )
    {
        fields.remove(0);
    } else if let Some((_, rest)) = first.rsplit_once(',') {
        fields[0] = rest;
    }
    if fields.len() == 3 {
        let date_fields: Vec<&str> = fields[0].split('-').collect();
        if date_fields.len() == 3 {
            fields.splice(0..1, date_fields);
        }
    }
    if fields.len() == 4 {
        let clock = fields[3];
        if let Some(at) = clock.find(|c| c == '+' || c == '-').filter(|at| *at > 0) {
            fields[3] = &clock[..at];
            fields.push(&clock[at..]);
        } else {
            fields.push("");
        }
    }
    let [mut day, mut month, mut year, mut clock, mut zone, ..] = fields.as_slice() else {
        return None;
    };
    if month_name(month).is_none() {
        std::mem::swap(&mut day, &mut month);
    }
    let month = month_name(month)?;
    if year.find(':').is_some_and(|at| at > 0) {
        std::mem::swap(&mut year, &mut clock);
    }
    year = year.strip_suffix(',').unwrap_or(year);
    if !year.chars().next()?.is_ascii_digit() {
        std::mem::swap(&mut year, &mut zone);
    }
    let mut year: i32 = year.parse().ok()?;
    if (0..100).contains(&year) {
        year += if year > 68 { 1900 } else { 2000 };
    }
    if !(1..=9999).contains(&year) {
        return None;
    }
    let day: u8 = day.strip_suffix(',').unwrap_or(day).parse().ok()?;
    let clock = clock.strip_suffix(',').unwrap_or(clock);
    let separator = if clock.contains(':') { ':' } else { '.' };
    let parts: Vec<&str> = clock.split(separator).collect();
    let (hour, minute, second) = match parts.as_slice() {
        [hour, minute] => (hour.parse().ok()?, minute.parse().ok()?, 0),
        [hour, minute, second] => (
            hour.parse().ok()?,
            minute.parse().ok()?,
            second.parse().ok()?,
        ),
        _ => return None,
    };
    let date = Date::from_calendar_date(year, month, day).ok()?;
    let time = Time::from_hms(hour, minute, second).ok()?;
    let mut display = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        date.year(),
        date.month() as u8,
        date.day(),
        time.hour(),
        time.minute(),
        time.second()
    );
    if let Some(seconds) = zone_seconds(zone).ok()? {
        let utc_offset = UtcOffset::from_whole_seconds(seconds).ok()?;
        let absolute = utc_offset.whole_seconds().abs();
        display.push_str(&format!(
            "{}{:02}:{:02}",
            if seconds < 0 { '-' } else { '+' },
            absolute / 3600,
            absolute % 3600 / 60
        ));
    }
    Some(display)
}

#[cfg(test)]
#[path = "email_rfc822_decode_tests.rs"]
mod tests;
