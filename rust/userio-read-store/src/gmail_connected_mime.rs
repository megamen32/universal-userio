//! Actual ordinary connected IMAP MIME observation, no ingress or cursor
//! write. The pinned mailparse decoder and existing pure body/HTML
//! presentation are reused; unsupported MIME shapes refuse the whole batch.
use crate::gmail_imap_wire::{GmailImapObservation, ImapError, RawGmailMessage};
use mailparse::{
    addrparse_header, parse_mail, DispositionType, MailAddr, MailHeaderMap, ParsedMail,
};
use serde_json::{json, Value};
use userio_core::{
    command::execute_pure, native_himalaya_read::HimalayaDisplayDecoder,
    native_himalaya_sender::CanonicalHimalayaDecoder,
};

pub(crate) struct ParsedGmailMessage {
    pub(crate) message_id: String,
    pub(crate) sender: String,
    pub(crate) body: String,
    pub(crate) received_at: f64,
    pub(crate) reconciliation: bool,
    /// Raw MIME evidence only, not a legacy published inbox attachment.
    pub(crate) attachments_present: bool,
}
pub(crate) struct ParsedGmailObservation {
    pub(crate) uid_validity: u32,
    pub(crate) initial: bool,
    pub(crate) messages: Vec<ParsedGmailMessage>,
    pub(crate) candidate_cursor: Option<String>,
}
fn text_projection(op: &str, input: Value) -> Result<String, ImapError> {
    let out = execute_pure(
        &json!({"version":1,"request_id":"connected-gmail-mime","operation":op,"input":input}),
    );
    if out["ok"] != true {
        return Err(ImapError::Protocol);
    }
    out["result"]["text"]
        .as_str()
        .map(str::to_owned)
        .ok_or(ImapError::Protocol)
}
struct BodyCandidate {
    plain: Option<String>,
    html: Option<String>,
    attachments_present: bool,
}
fn body_candidate(mail: &ParsedMail<'_>, depth: usize) -> Result<BodyCandidate, ImapError> {
    if depth > 16 {
        return Err(ImapError::TooLarge);
    }
    if mail.get_content_disposition().disposition == DispositionType::Attachment {
        // Python get_body excludes nested attachments. Its standalone
        // nonmultipart get_content can produce arbitrary binary repr; this
        // unsupported shape must not be acknowledged as an empty mail.
        if depth == 0 {
            return Err(ImapError::Protocol);
        }
        return Ok(BodyCandidate {
            plain: None,
            html: None,
            attachments_present: true,
        });
    }
    let ty = mail.ctype.mimetype.as_str();
    if matches!(ty, "multipart/alternative" | "multipart/mixed") {
        if mail.subparts.is_empty() || mail.subparts.len() > 128 {
            return Err(ImapError::Protocol);
        }
        let mut chosen = BodyCandidate {
            plain: None,
            html: None,
            attachments_present: false,
        };
        for part in &mail.subparts {
            let part = body_candidate(part, depth + 1)?;
            chosen.attachments_present |= part.attachments_present;
            if chosen.plain.is_none() {
                chosen.plain = part.plain;
            }
            if chosen.html.is_none() {
                chosen.html = part.html;
            }
        }
        Ok(chosen)
    } else if matches!(ty, "text/plain" | "text/html") && mail.subparts.is_empty() {
        let text = mail.get_body().map_err(|_| ImapError::Protocol)?;
        if ty == "text/plain" {
            Ok(BodyCandidate {
                plain: Some(text),
                html: None,
                attachments_present: false,
            })
        } else {
            Ok(BodyCandidate {
                plain: None,
                html: Some(text),
                attachments_present: false,
            })
        }
    } else {
        // Related/embedded roots or unknown text handling cannot be treated
        // as a successful empty mail, since that could advance its cursor.
        Err(ImapError::Protocol)
    }
}
fn project_row(
    account: &str,
    validity: u32,
    initial: bool,
    row: RawGmailMessage,
    now: f64,
) -> Result<ParsedGmailMessage, ImapError> {
    if !now.is_finite() || now <= 1.0 || validity == 0 || row.uid == 0 {
        return Err(ImapError::Configuration);
    }
    let mail = parse_mail(&row.rfc822).map_err(|_| ImapError::Protocol)?;
    let sender = if let Some(header) = mail.headers.get_first_header("From") {
        let addresses = addrparse_header(header).map_err(|_| ImapError::Protocol)?;
        match addresses.first() {
            Some(MailAddr::Single(single)) => single.addr.clone(),
            Some(MailAddr::Group(group)) => group
                .addrs
                .first()
                .map(|single| single.addr.clone())
                .unwrap_or_default(),
            None => String::new(),
        }
    } else {
        String::new()
    };
    let sender = if sender.is_empty() {
        "unknown".into()
    } else {
        sender
    };
    let subject = mail
        .headers
        .get_first_value("Subject")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Без темы".into());
    let candidate = body_candidate(&mail, 0)?;
    let attachments_present = candidate.attachments_present;
    let body = if let Some(plain) = candidate.plain {
        plain
    } else if let Some(html) = candidate.html {
        let visible = CanonicalHimalayaDecoder::default()
            .visible_html(&html)
            .map_err(|_| ImapError::Protocol)?;
        text_projection(
            "mail.normalize_visible_html",
            json!({"visible_text":visible}),
        )?
    } else {
        String::new()
    };
    let body = text_projection("mail.project_imap_body", json!({"body":body}))?;
    let received_at = mail
        .headers
        .get_first_value("Date")
        .and_then(|date| mailparse::dateparse(&date).ok())
        .map(|date| date as f64)
        .filter(|date| *date > 1.0 && *date < now + 3600.0)
        .unwrap_or(now);
    Ok(ParsedGmailMessage {
        message_id: format!("{account}:{validity}:{}", row.uid),
        sender,
        body: format!("Тема: {subject}\n\n{body}"),
        received_at,
        reconciliation: initial,
        attachments_present,
    })
}
pub(crate) fn project_observation(
    account: &str,
    observation: GmailImapObservation,
    now: f64,
) -> Result<ParsedGmailObservation, ImapError> {
    // Exact row source is retained by the caller. This pure projection
    // neither admits an account nor supplies a durable storage receipt.
    if account.is_empty() {
        return Err(ImapError::Configuration);
    }
    let messages = observation
        .messages
        .into_iter()
        .map(|row| {
            project_row(
                account,
                observation.uid_validity,
                observation.initial,
                row,
                now,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ParsedGmailObservation {
        uid_validity: observation.uid_validity,
        initial: observation.initial,
        messages,
        candidate_cursor: observation.candidate_cursor,
    })
}
#[cfg(test)]
#[path = "gmail_connected_mime_tests.rs"]
mod tests;
