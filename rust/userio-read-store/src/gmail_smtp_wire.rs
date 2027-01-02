//! Actual fixed Gmail SMTP STARTTLS source for the existing named
//! GmailMessenger/Himalaya approved reply shape. No admitted caller, password
//! helper, Sent append/readback, durable receipt or automatic retry.
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use userio_core::{
    gmail_role_aliases::is_literal_named_himalaya_alias,
    native_himalaya_sender::canonical_sender_address,
};

pub(crate) const SMTP_HOST: &str = "smtp.gmail.com";
pub(crate) const SMTP_PORT: u16 = 587;
const MAX_LINE: usize = 8192;
const MAX_REPLY_LINES: usize = 64;
const MAX_MESSAGE: usize = 512 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SmtpError {
    Configuration,
    Transport,
    Protocol,
    Refused,
    TooLarge,
}
fn exact_address(value: &str) -> bool {
    value.is_ascii()
        && value.len() <= 254
        && canonical_sender_address(value).ok().flatten().as_deref() == Some(value)
}
fn action_id_valid(v: &str) -> bool {
    v.strip_prefix("action_").is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}
fn source_id_valid(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 512
        && v.contains('@')
        && v.bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>' | b'"' | b'\\'))
}
// Consistency of existing selected named SMTP config, not an actual
// credential or owner grant. The existing protected config/password
// publisher and admitted bound draft caller must still supply these values.
pub(crate) struct SelectedSmtpIdentity<'a> {
    owner: &'a str,
    account: &'a str,
    alias: &'a str,
    sender: &'a str,
    password: &'a str,
}
impl<'a> SelectedSmtpIdentity<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_selected_config(
        owner: &'a str,
        account: &'a str,
        alias: &'a str,
        credential_ref: &str,
        config_alias: &str,
        expected_sender: &'a str,
        authcid: &str,
        host: &str,
        port: u16,
        starttls: bool,
        only_plain: bool,
        password: &'a str,
    ) -> Result<Self, SmtpError> {
        if owner.is_empty()
            || account.is_empty()
            || !is_literal_named_himalaya_alias(alias)
            || credential_ref != format!("himalaya:{alias}")
            || config_alias != alias
            || host != SMTP_HOST
            || port != SMTP_PORT
            || !starttls
            || !only_plain
            || !exact_address(expected_sender)
            || authcid != expected_sender
            || password.is_empty()
            || password.len() > 4096
            || password.bytes().any(|b| b.is_ascii_control())
        {
            return Err(SmtpError::Configuration);
        }
        Ok(Self {
            owner,
            account,
            alias,
            sender: expected_sender,
            password,
        })
    }
}
pub(crate) struct PreparedSmtpReply<'a> {
    owner: &'a str,
    account: &'a str,
    alias: &'a str,
    sender: &'a str,
    peer: &'a str,
    message_id: String,
    raw: Vec<u8>,
}
impl<'a> PreparedSmtpReply<'a> {
    /// Only the exact existing approved Messenger reply shape is supported.
    /// The caller still owns the actual source hash, bound action/durable
    /// claim, and the authority to issue this single SMTP attempt.
    pub(crate) fn from_bound_reply(
        selected: &'a SelectedSmtpIdentity<'_>,
        owner: &'a str,
        account: &'a str,
        action_id: &str,
        peer: &'a str,
        source_id: &str,
        subject: &str,
        body: &str,
    ) -> Result<Self, SmtpError> {
        if selected.owner != owner
            || selected.account != account
            || !action_id_valid(action_id)
            || !exact_address(peer)
            || !source_id_valid(source_id)
            || !subject.to_ascii_lowercase().starts_with("re:")
            || subject.chars().count() > 998
            || subject.chars().any(|c| c.is_control())
            || body.is_empty()
            || body.len() > MAX_MESSAGE
            || body
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(SmtpError::Configuration);
        }
        let message_id = format!(
            "{:x}@userio.local",
            Sha256::digest(format!("{}\0{action_id}", selected.alias).as_bytes())
        );
        let raw = render_message(selected.sender, peer, subject, source_id, &message_id, body)?;
        Ok(Self {
            owner,
            account,
            alias: selected.alias,
            sender: selected.sender,
            peer,
            message_id,
            raw,
        })
    }
    fn matches(&self, identity: &SelectedSmtpIdentity<'_>) -> bool {
        self.owner == identity.owner
            && self.account == identity.account
            && self.alias == identity.alias
            && self.sender == identity.sender
    }
}
fn encode_subject(subject: &str) -> String {
    if subject.is_ascii() && subject.len() <= 900 {
        return subject.to_owned();
    }
    let mut parts = Vec::new();
    let mut piece = String::new();
    for ch in subject.chars() {
        if piece.len() + ch.len_utf8() > 45 && !piece.is_empty() {
            parts.push(format!("=?UTF-8?B?{}?=", STANDARD.encode(piece.as_bytes())));
            piece.clear();
        }
        piece.push(ch);
    }
    if !piece.is_empty() {
        parts.push(format!("=?UTF-8?B?{}?=", STANDARD.encode(piece.as_bytes())));
    }
    parts.join("\r\n ")
}
fn render_message(
    sender: &str,
    peer: &str,
    subject: &str,
    source_id: &str,
    message_id: &str,
    body: &str,
) -> Result<Vec<u8>, SmtpError> {
    // Equivalent decoded MIME text to EmailMessage.set_content; canonical
    // CRLF and base64 keep the SMTP data 7-bit safe without 8BITMIME.
    let mut normalized = body
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace(['\u{85}', '\u{2028}', '\u{2029}'], "\n");
    if !normalized.ends_with('\n') {
        normalized.push('\n');
    }
    let encoded = STANDARD.encode(normalized.replace('\n', "\r\n").as_bytes());
    let mut raw=format!("From: {sender}\r\nTo: {peer}\r\nSubject: {}\r\nMessage-ID: <{message_id}>\r\nIn-Reply-To: <{source_id}>\r\nReferences: <{source_id}>\r\nContent-Type: text/plain; charset=\"utf-8\"\r\nContent-Transfer-Encoding: base64\r\nMIME-Version: 1.0\r\n\r\n",encode_subject(subject)).into_bytes();
    for piece in encoded.as_bytes().chunks(76) {
        raw.extend_from_slice(piece);
        raw.extend_from_slice(b"\r\n");
    }
    if raw.len() > MAX_MESSAGE {
        return Err(SmtpError::TooLarge);
    }
    Ok(raw)
}

struct Reply {
    code: u16,
    lines: Vec<String>,
}
impl Reply {
    fn contains_capability(&self, name: &str) -> bool {
        self.lines.iter().any(|line| {
            line.split_ascii_whitespace()
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case(name))
        })
    }
    fn auth_plain(&self) -> bool {
        self.lines.iter().any(|line| {
            let mut words = line.split_ascii_whitespace();
            words
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case("AUTH"))
                && words.any(|word| word.eq_ignore_ascii_case("PLAIN"))
        })
    }
}
struct Wire<S: Read + Write> {
    io: BufReader<S>,
}
impl<S: Read + Write> Wire<S> {
    fn new(stream: S) -> Self {
        Self {
            io: BufReader::new(stream),
        }
    }
    fn line(&mut self) -> Result<String, SmtpError> {
        let mut line = Vec::new();
        loop {
            let part = self.io.fill_buf().map_err(|_| SmtpError::Transport)?;
            if part.is_empty() {
                return Err(SmtpError::Transport);
            }
            let newline = part.iter().position(|b| *b == b'\n');
            let count = newline.map_or(part.len(), |i| i + 1);
            if line.len().checked_add(count).is_none_or(|n| n > MAX_LINE) {
                return Err(SmtpError::TooLarge);
            }
            line.extend_from_slice(&part[..count]);
            self.io.consume(count);
            if newline.is_some() {
                break;
            }
        }
        if !line.ends_with(b"\r\n") {
            return Err(SmtpError::Protocol);
        }
        line.truncate(line.len() - 2);
        String::from_utf8(line).map_err(|_| SmtpError::Protocol)
    }
    fn read_reply(&mut self) -> Result<Reply, SmtpError> {
        let mut code = None;
        let mut lines = Vec::new();
        for _ in 0..MAX_REPLY_LINES {
            let line = self.line()?;
            let bytes = line.as_bytes();
            if bytes.len() < 3 || !bytes[..3].iter().all(u8::is_ascii_digit) {
                return Err(SmtpError::Protocol);
            }
            let actual = line[..3].parse::<u16>().map_err(|_| SmtpError::Protocol)?;
            if !(200..=599).contains(&actual) || code.is_some_and(|c| c != actual) {
                return Err(SmtpError::Protocol);
            }
            code = Some(actual);
            if bytes.len() == 3 {
                return Ok(Reply {
                    code: actual,
                    lines,
                });
            }
            if !matches!(bytes[3], b' ' | b'-') {
                return Err(SmtpError::Protocol);
            }
            lines.push(line[4..].to_owned());
            if bytes[3] == b' ' {
                return Ok(Reply {
                    code: actual,
                    lines,
                });
            }
        }
        Err(SmtpError::TooLarge)
    }
    fn command(
        &mut self,
        command: &str,
        verify: &mut impl FnMut() -> Result<(), SmtpError>,
    ) -> Result<Reply, SmtpError> {
        verify()?;
        self.io
            .get_mut()
            .write_all(format!("{command}\r\n").as_bytes())
            .map_err(|_| SmtpError::Transport)?;
        self.io
            .get_mut()
            .flush()
            .map_err(|_| SmtpError::Transport)?;
        let reply = self.read_reply()?;
        verify()?;
        Ok(reply)
    }
    fn data(&mut self, raw: &[u8]) -> Result<(), SmtpError> {
        // Fixed MIME is CRLF terminated. Dot-stuff any leading period,
        // never allow the message body to become an SMTP command.
        let mut data = Vec::with_capacity(raw.len() + 16);
        let mut start = true;
        for &b in raw {
            if start && b == b'.' {
                data.push(b'.');
            }
            data.push(b);
            start = b == b'\n';
        }
        if !data.ends_with(b"\r\n") {
            data.extend_from_slice(b"\r\n");
        }
        data.extend_from_slice(b".\r\n");
        self.io
            .get_mut()
            .write_all(&data)
            .map_err(|_| SmtpError::Transport)?;
        self.io.get_mut().flush().map_err(|_| SmtpError::Transport)
    }
    fn finish(self) -> S {
        self.io.into_inner()
    }
}
fn starttls_phase<S: Read + Write>(
    stream: S,
    verify: &mut impl FnMut() -> Result<(), SmtpError>,
) -> Result<S, SmtpError> {
    let mut wire = Wire::new(stream);
    verify()?;
    if wire.read_reply()?.code != 220 {
        return Err(SmtpError::Refused);
    }
    let ehlo = wire.command("EHLO userio.local", verify)?;
    if ehlo.code != 250 || !ehlo.contains_capability("STARTTLS") {
        return Err(SmtpError::Refused);
    }
    if wire.command("STARTTLS", verify)?.code != 220 {
        return Err(SmtpError::Refused);
    }
    // No unread plaintext may cross the upgrade boundary into TLS.
    if !wire.io.buffer().is_empty() {
        return Err(SmtpError::Protocol);
    }
    Ok(wire.finish())
}
pub(crate) struct SmtpAcceptance {
    pub(crate) message_id: String,
    /// DATA was positively accepted even if retained scope drifted during
    /// the exchange. This observation is not a new grant or Sent receipt.
    pub(crate) scope_still_current: bool,
}
pub(crate) enum SubmissionOutcome {
    NotSubmitted,
    Rejected,
    Unknown,
    Accepted(SmtpAcceptance),
}
fn submit_secure<S: Read + Write>(
    stream: S,
    selected: &SelectedSmtpIdentity<'_>,
    draft: &PreparedSmtpReply<'_>,
    verify: &mut impl FnMut() -> Result<(), SmtpError>,
) -> (SubmissionOutcome, S) {
    let mut wire = Wire::new(stream);
    let result = submit_one(&mut wire, selected, draft, verify);
    (result, wire.finish())
}
fn submit_one<S: Read + Write>(
    wire: &mut Wire<S>,
    selected: &SelectedSmtpIdentity<'_>,
    draft: &PreparedSmtpReply<'_>,
    verify: &mut impl FnMut() -> Result<(), SmtpError>,
) -> SubmissionOutcome {
    if !draft.matches(selected) || verify().is_err() {
        return SubmissionOutcome::NotSubmitted;
    }
    let ehlo = match wire.command("EHLO userio.local", verify) {
        Ok(v) => v,
        Err(_) => return SubmissionOutcome::NotSubmitted,
    };
    if ehlo.code != 250 || !ehlo.auth_plain() {
        return SubmissionOutcome::Rejected;
    }
    let auth = STANDARD.encode(format!("\0{}\0{}", selected.sender, selected.password).as_bytes());
    for (cmd, expected) in [
        (format!("AUTH PLAIN {auth}"), 235),
        (format!("MAIL FROM:<{}>", draft.sender), 250),
        (format!("RCPT TO:<{}>", draft.peer), 250),
        ("DATA".to_owned(), 354),
    ] {
        let reply = match wire.command(&cmd, verify) {
            Ok(v) => v,
            Err(_) => return SubmissionOutcome::NotSubmitted,
        };
        if reply.code != expected && !(cmd.starts_with("RCPT TO:") && reply.code == 251) {
            return SubmissionOutcome::Rejected;
        }
    }
    // Before the first body byte there is no submission; after a write is
    // attempted, a lost/malformed ACK is UNKNOWN and must never be replayed.
    if verify().is_err() {
        return SubmissionOutcome::NotSubmitted;
    }
    if wire.data(&draft.raw).is_err() {
        return SubmissionOutcome::Unknown;
    }
    let ack = match wire.read_reply() {
        Ok(v) => v,
        Err(_) => return SubmissionOutcome::Unknown,
    };
    if ack.code == 250 {
        let current = verify().is_ok();
        if current {
            let _ = wire.command("QUIT", verify);
        }
        // Cleanup failure cannot erase accepted DATA.
        SubmissionOutcome::Accepted(SmtpAcceptance {
            message_id: draft.message_id.clone(),
            scope_still_current: current,
        })
    } else if (400..=599).contains(&ack.code) {
        SubmissionOutcome::Rejected
    } else {
        SubmissionOutcome::Unknown
    }
}

#[path = "gmail_smtp_tls.rs"]
mod tls;
#[allow(unused_imports)]
pub(crate) use tls::submit_selected_gmail_tls;
#[cfg(test)]
#[path = "gmail_smtp_wire_tests.rs"]
mod tests;
