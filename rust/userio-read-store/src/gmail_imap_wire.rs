//! Actual read-only IMAP wire for the current user-owned Gmail connection
//! (provider=email, fixed imap.gmail.com:993). No configured worker, secret
//! reader, mailbox mutation, ingress, or cursor write is installed here.
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};

pub(crate) const GMAIL_HOST: &str = "imap.gmail.com";
pub(crate) const GMAIL_PORT: u16 = 993;
const MAX_LINE: usize = 1024 * 1024;
const MAX_LITERAL: usize = 16 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;
const MAX_RESPONSE_LINES: usize = 8192;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ImapError {
    Configuration,
    Transport,
    Protocol,
    Refused,
    TooLarge,
    Changed,
}

// Exact shape of the existing selected ConnectorSecrets record. This check
// proves consistency only; caller must retain actual owner/slot/vault/TLS
// source. No generic account grant or raw credential getter.
pub(crate) struct SelectedGmailIdentity<'a> {
    username: &'a str,
    password: &'a str,
}
impl<'a> SelectedGmailIdentity<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_selected_record(
        owner: &str,
        account: &str,
        record_owner: &str,
        record_account: &str,
        display: &str,
        provider: &str,
        host: &str,
        port: u16,
        username: &'a str,
        password: &'a str,
    ) -> Result<Self, ImapError> {
        let mut parts = username.split('@');
        let local = parts.next().unwrap_or_default();
        let domain = parts.next().unwrap_or_default();
        if owner.is_empty()
            || owner != record_owner
            || account != record_account
            || provider != "email"
            || host != GMAIL_HOST
            || port != GMAIL_PORT
            || display != username
            || local.is_empty()
            || domain.is_empty()
            || parts.next().is_some()
            || username.len() > 254
            || !username.bytes().all(|b| {
                b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(b, b'.' | b'_' | b'+' | b'-' | b'@')
            })
            || password.is_empty()
            || password.len() > 4096
            || !password
                .bytes()
                .all(|b| b.is_ascii() && !b.is_ascii_control())
        {
            return Err(ImapError::Configuration);
        }
        let hash = format!(
            "{:x}",
            Sha256::digest(format!("{owner}\0{host}\0{username}").as_bytes())
        );
        if account != format!("email:{}", &hash[..28]) {
            return Err(ImapError::Configuration);
        }
        Ok(Self { username, password })
    }
}
fn quoted(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}
fn checked_uid(value: &str) -> Result<u32, ImapError> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ImapError::Protocol);
    }
    value
        .parse::<u32>()
        .ok()
        .filter(|n| *n != 0)
        .ok_or(ImapError::Protocol)
}
fn response_code<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (_, suffix) = line.split_once('[')?;
    let (value, _) = suffix.split_once(']')?;
    let (code, arg) = value.split_once(' ')?;
    code.eq_ignore_ascii_case(name).then_some(arg)
}
pub(crate) struct RawGmailMessage {
    pub(crate) uid: u32,
    pub(crate) rfc822: Vec<u8>,
}
pub(crate) struct GmailImapObservation {
    pub(crate) uid_validity: u32,
    pub(crate) initial: bool,
    pub(crate) messages: Vec<RawGmailMessage>,
    /// Proposal only; never durable cursor advance or receipt.
    pub(crate) candidate_cursor: Option<String>,
}
pub(crate) struct GmailImapSession<S: Read + Write> {
    io: BufReader<S>,
    tag: u32,
    validity: u32,
    used: bool,
    failed: bool,
    logged_out: bool,
}
impl<S: Read + Write> GmailImapSession<S> {
    pub(crate) fn open(stream: S, identity: &SelectedGmailIdentity<'_>) -> Result<Self, ImapError> {
        Self::open_checked(stream, identity, &mut || Ok(()))
    }
    pub(super) fn open_checked(
        stream: S,
        identity: &SelectedGmailIdentity<'_>,
        verify: &mut impl FnMut() -> Result<(), ImapError>,
    ) -> Result<Self, ImapError> {
        verify()?;
        let mut session = Self {
            io: BufReader::new(stream),
            tag: 0,
            validity: 0,
            used: false,
            failed: false,
            logged_out: false,
        };
        let greeting = session.line()?;
        if !greeting.starts_with("* OK ") {
            return Err(ImapError::Protocol);
        }
        let mut capability = false;
        session.command("CAPABILITY", false, verify, |_, line| {
            if let Some(items) = line.strip_prefix("* CAPABILITY ") {
                if capability {
                    return Err(ImapError::Protocol);
                }
                capability = items.split_ascii_whitespace().any(|v| {
                    v.eq_ignore_ascii_case("IMAP4REV1") || v.eq_ignore_ascii_case("IMAP4REV2")
                });
            }
            Ok(())
        })?;
        if !capability {
            return Err(ImapError::Protocol);
        }
        session.command(
            &format!("LOGIN {} {}", identity.username, quoted(identity.password)),
            false,
            verify,
            |_, _| Ok(()),
        )?;
        let mut validity = None;
        let done = session.command("EXAMINE INBOX", false, verify, |_, line| {
            if let Some(raw) = response_code(line, "UIDVALIDITY") {
                if validity.replace(checked_uid(raw)?).is_some() {
                    return Err(ImapError::Protocol);
                }
            }
            Ok(())
        })?;
        if let Some(raw) = response_code(&done, "UIDVALIDITY") {
            if validity.replace(checked_uid(raw)?).is_some() {
                return Err(ImapError::Protocol);
            }
        }
        if !done.starts_with("OK [READ-ONLY]") {
            return Err(ImapError::Protocol);
        }
        session.validity = validity.ok_or(ImapError::Protocol)?;
        verify()?;
        Ok(session)
    }
    fn line(&mut self) -> Result<String, ImapError> {
        let mut line = Vec::new();
        loop {
            let part = self.io.fill_buf().map_err(|_| ImapError::Transport)?;
            if part.is_empty() {
                return Err(ImapError::Transport);
            }
            let newline = part.iter().position(|b| *b == b'\n');
            let count = newline.map_or(part.len(), |n| n + 1);
            if line.len().checked_add(count).is_none_or(|n| n > MAX_LINE) {
                return Err(ImapError::TooLarge);
            }
            line.extend_from_slice(&part[..count]);
            self.io.consume(count);
            if newline.is_some() {
                break;
            }
        }
        if !line.ends_with(b"\r\n") {
            return Err(ImapError::Protocol);
        }
        line.truncate(line.len() - 2);
        String::from_utf8(line).map_err(|_| ImapError::Protocol)
    }
    fn command(
        &mut self,
        command: &str,
        logout: bool,
        verify: &mut impl FnMut() -> Result<(), ImapError>,
        mut handle: impl FnMut(&mut Self, &str) -> Result<(), ImapError>,
    ) -> Result<String, ImapError> {
        verify()?;
        self.tag = self.tag.checked_add(1).ok_or(ImapError::TooLarge)?;
        let tag = format!("A{:04}", self.tag);
        self.io
            .get_mut()
            .write_all(format!("{tag} {command}\r\n").as_bytes())
            .map_err(|_| ImapError::Transport)?;
        self.io
            .get_mut()
            .flush()
            .map_err(|_| ImapError::Transport)?;
        let prefix = format!("{tag} ");
        for _ in 0..MAX_RESPONSE_LINES {
            let line = self.line()?;
            if self.validity != 0 {
                if line.contains("[READ-WRITE]") {
                    return Err(ImapError::Changed);
                }
                if let Some(raw) = response_code(&line, "UIDVALIDITY") {
                    if checked_uid(raw)? != self.validity {
                        return Err(ImapError::Changed);
                    }
                }
            }
            if let Some(done) = line.strip_prefix(&prefix) {
                let code = done
                    .split_ascii_whitespace()
                    .next()
                    .ok_or(ImapError::Protocol)?;
                verify()?;
                return if code == "OK" {
                    Ok(done.to_owned())
                } else if matches!(code, "NO" | "BAD") {
                    Err(ImapError::Refused)
                } else {
                    Err(ImapError::Protocol)
                };
            }
            if !line.starts_with("* ") {
                return Err(ImapError::Protocol);
            }
            if line.starts_with("* BYE") && !logout {
                return Err(ImapError::Transport);
            }
            // Never interpret bytes of an unexpected literal as a tagged
            // status line. Only the exact UID FETCH parser owns literals.
            if line.ends_with('}') && !command.starts_with("UID FETCH ") {
                return Err(ImapError::Protocol);
            }
            handle(self, &line)?;
        }
        Err(ImapError::TooLarge)
    }
    fn search(
        &mut self,
        verify: &mut impl FnMut() -> Result<(), ImapError>,
    ) -> Result<Vec<u32>, ImapError> {
        let mut selected = None;
        self.command("UID SEARCH ALL", false, verify, |_, line| {
            if line == "* SEARCH" || line.starts_with("* SEARCH ") {
                if selected.is_some() {
                    return Err(ImapError::Protocol);
                }
                let raw = line.strip_prefix("* SEARCH").unwrap();
                let mut ids = Vec::new();
                let mut seen = std::collections::BTreeSet::new();
                for item in raw.split_ascii_whitespace() {
                    let uid = checked_uid(item)?;
                    if ids.len() >= MAX_ROWS {
                        return Err(ImapError::TooLarge);
                    }
                    if !seen.insert(uid) {
                        return Err(ImapError::Protocol);
                    }
                    ids.push(uid);
                }
                selected = Some(ids);
            }
            Ok(())
        })?;
        selected.ok_or(ImapError::Protocol)
    }
    fn fetch(
        &mut self,
        uid: u32,
        verify: &mut impl FnMut() -> Result<(), ImapError>,
    ) -> Result<Vec<u8>, ImapError> {
        let mut message = None;
        self.command(
            &format!("UID FETCH {uid} (BODY.PEEK[])"),
            false,
            verify,
            |session, line| {
                let Some(rest) = line.strip_prefix("* ") else {
                    return Err(ImapError::Protocol);
                };
                let Some((seq, rest)) = rest.split_once(' ') else {
                    return Ok(());
                };
                let Some(fetch) = rest.strip_prefix("FETCH (") else {
                    return if line.ends_with('}') {
                        Err(ImapError::Protocol)
                    } else {
                        Ok(())
                    };
                };
                checked_uid(seq)?;
                if message.is_some() {
                    return Err(ImapError::Protocol);
                }
                let (fields, literal) = fetch.rsplit_once(" {").ok_or(ImapError::Protocol)?;
                let length = literal.strip_suffix('}').ok_or(ImapError::Protocol)?;
                if length.is_empty() || !length.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(ImapError::Protocol);
                }
                let length = length.parse::<usize>().map_err(|_| ImapError::TooLarge)?;
                if length == 0 || length > MAX_LITERAL {
                    return Err(ImapError::TooLarge);
                }
                let fields = fields.split_ascii_whitespace().collect::<Vec<_>>();
                let before_uid = match fields.as_slice() {
                    ["UID", raw, "BODY[]"] => Some(checked_uid(raw)?),
                    ["BODY[]"] => None,
                    _ => return Err(ImapError::Protocol),
                };
                if before_uid.is_some_and(|n| n != uid) {
                    return Err(ImapError::Changed);
                }
                let mut raw = vec![0; length];
                session
                    .io
                    .read_exact(&mut raw)
                    .map_err(|_| ImapError::Transport)?;
                let tail = session.line()?;
                let actual = match before_uid {
                    Some(n) if tail == ")" => n,
                    None => checked_uid(
                        tail.strip_prefix(" UID ")
                            .and_then(|v| v.strip_suffix(')'))
                            .ok_or(ImapError::Protocol)?,
                    )?,
                    _ => return Err(ImapError::Protocol),
                };
                if actual != uid {
                    return Err(ImapError::Changed);
                }
                message = Some(raw);
                Ok(())
            },
        )?;
        message.ok_or(ImapError::Protocol)
    }
    pub(crate) fn observe(
        &mut self,
        prior: Option<&str>,
    ) -> Result<GmailImapObservation, ImapError> {
        self.observe_checked(prior, &mut || Ok(()))
    }
    pub(crate) fn observe_checked(
        &mut self,
        prior: Option<&str>,
        verify: &mut impl FnMut() -> Result<(), ImapError>,
    ) -> Result<GmailImapObservation, ImapError> {
        if self.used || self.failed || self.logged_out {
            return Err(ImapError::Changed);
        }
        self.used = true;
        let result = self.observe_once(prior, verify);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn observe_once(
        &mut self,
        prior: Option<&str>,
        verify: &mut impl FnMut() -> Result<(), ImapError>,
    ) -> Result<GmailImapObservation, ImapError> {
        let ids = self.search(verify)?;
        let (stored_validity, stored_uid) = match prior {
            None => ("", ""),
            Some(value) => value.split_once(':').unwrap_or(("", value)),
        };
        let changed = !stored_validity.is_empty() && checked_uid(stored_validity)? != self.validity;
        let initial = prior.is_none() || changed;
        let position = if initial || stored_uid.is_empty() {
            0
        } else {
            stored_uid
                .parse::<u32>()
                .map_err(|_| ImapError::Configuration)?
        };
        let pending: Vec<_> = if initial {
            ids[ids.len().saturating_sub(25)..]
                .iter()
                .copied()
                .collect()
        } else {
            ids.iter()
                .copied()
                .filter(|n| *n > position)
                .take(100)
                .collect()
        };
        let mut messages = Vec::with_capacity(pending.len());
        // Keep a finite aggregate per observation (legacy can send larger
        // messages; this explicit prototype refuses rather than truncates).
        let mut total = 0usize;
        for uid in pending {
            let rfc822 = self.fetch(uid, verify)?;
            total = total.checked_add(rfc822.len()).ok_or(ImapError::TooLarge)?;
            if total > 64 * 1024 * 1024 {
                return Err(ImapError::TooLarge);
            }
            messages.push(RawGmailMessage { uid, rfc822 });
        }
        let candidate = messages
            .last()
            .map(|m| m.uid)
            .or_else(|| initial.then(|| ids.iter().copied().max().unwrap_or(0)));
        Ok(GmailImapObservation {
            uid_validity: self.validity,
            initial,
            messages,
            candidate_cursor: candidate.map(|n| format!("{}:{n}", self.validity)),
        })
    }
    pub(crate) fn logout(&mut self) -> Result<(), ImapError> {
        self.logout_checked(&mut || Ok(()))
    }
    pub(crate) fn logout_checked(
        &mut self,
        verify: &mut impl FnMut() -> Result<(), ImapError>,
    ) -> Result<(), ImapError> {
        if self.failed || self.logged_out {
            return Err(ImapError::Changed);
        }
        self.logged_out = true;
        self.command("LOGOUT", true, verify, |_, _| Ok(()))?;
        Ok(())
    }
}

#[path = "gmail_imap_tls.rs"]
mod tls;
#[allow(unused_imports)]
pub(crate) use tls::open_selected_gmail_tls;
use tls::selected_tls_config;
#[cfg(test)]
#[path = "gmail_imap_wire_tests.rs"]
mod tests;
