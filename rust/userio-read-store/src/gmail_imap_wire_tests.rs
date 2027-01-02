use super::*;
use std::collections::VecDeque;
use std::io::{self, Read, Write};

#[derive(serde::Deserialize)]
struct Turn {
    command: String,
    response: String,
}
#[derive(serde::Deserialize)]
struct Case {
    greeting: String,
    turns: Vec<Turn>,
    received: Vec<String>,
    candidate: Option<String>,
}
struct MockStream {
    input: VecDeque<u8>,
    turns: VecDeque<Turn>,
    written: Vec<u8>,
    count: usize,
}
impl MockStream {
    fn case(case: Case) -> Self {
        Self {
            input: case.greeting.into_bytes().into(),
            turns: case.turns.into(),
            written: Vec::new(),
            count: 0,
        }
    }
}
impl Read for MockStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.input.len());
        for b in &mut buf[..n] {
            *b = self.input.pop_front().unwrap();
        }
        Ok(n)
    }
}
impl Write for MockStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.written.extend_from_slice(buf);
        if self.written.ends_with(b"\r\n") {
            self.count += 1;
            let turn = self.turns.pop_front().expect("unplanned IMAP command");
            assert_eq!(
                self.written,
                format!("A{:04} {}\r\n", self.count, turn.command).as_bytes()
            );
            self.written.clear();
            self.input.extend(turn.response.into_bytes());
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn case(name: &str) -> Case {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/gmail_imap_legacy_wire.json"
    ))
    .unwrap();
    serde_json::from_value(fixture[name].clone()).unwrap()
}
fn expected_account() -> String {
    format!(
        "email:{}",
        &format!(
            "{:x}",
            sha2::Sha256::digest(b"fixture-owner\0imap.gmail.com\0fixture@gmail.invalid")
        )[..28]
    )
}
fn selected<'a>(
    account: &'a str,
    password: &'a str,
) -> Result<SelectedGmailIdentity<'a>, ImapError> {
    SelectedGmailIdentity::from_selected_record(
        "fixture-owner",
        account,
        "fixture-owner",
        account,
        "fixture@gmail.invalid",
        "email",
        "imap.gmail.com",
        993,
        "fixture@gmail.invalid",
        password,
    )
}
#[test]
fn legacy_actual_wire_read_only_and_uidvalidity_cursor_observation() {
    for (name, prior) in [
        ("initial", None),
        ("existing", Some("42:21")),
        ("reset", Some("41:999")),
    ] {
        let case = case(name);
        let candidate = case.candidate.clone();
        let expected = case
            .received
            .iter()
            .map(|s| s.rsplit(':').next().unwrap().parse::<u32>().unwrap())
            .collect::<Vec<_>>();
        let account = expected_account();
        let identity = selected(&account, "fixture-password").unwrap();
        let mut session = GmailImapSession::open(MockStream::case(case), &identity).unwrap();
        let observed = session.observe(prior).unwrap();
        assert_eq!(observed.uid_validity, 42);
        assert_eq!(observed.initial, name != "existing");
        assert_eq!(
            observed.messages.iter().map(|m| m.uid).collect::<Vec<_>>(),
            expected
        );
        assert!(observed
            .messages
            .iter()
            .all(|m| m.rfc822.ends_with(b"hello\r\n")));
        assert_eq!(observed.candidate_cursor, candidate);
        session.logout().unwrap();
        assert!(session.io.get_ref().turns.is_empty());
    }
}
#[test]
fn wrong_identity_uid_and_no_read_only_proof_refuse() {
    let account = expected_account();
    assert!(selected("email:foreign", "fixture-password").is_err());
    assert!(selected(&account, "bad\r\nUID STORE").is_err());
    let identity = selected(&account, "fixture-password").unwrap();
    let mut bad = case("initial");
    bad.turns[4].response = bad.turns[4].response.replace("UID 21", "UID 99");
    let mut session = GmailImapSession::open(MockStream::case(bad), &identity).unwrap();
    assert!(session.observe(None).is_err());
    let count = session.io.get_ref().count;
    assert!(session.observe(None).is_err());
    assert_eq!(session.io.get_ref().count, count);
    let mut bad = case("initial");
    bad.turns[2].response = bad.turns[2].response.replace("[READ-ONLY]", "[READ-WRITE]");
    assert!(GmailImapSession::open(MockStream::case(bad), &identity).is_err());
}
#[test]
fn explicit_tls_fixture_only_ca_no_default_fallback() {
    let ca = include_bytes!("../../userio-provider-http/tests/fixtures/semantic_fictional_ca.pem");
    assert!(selected_tls_config(ca).is_ok());
    assert!(selected_tls_config(b"").is_err());
    let mut mixed = ca.to_vec();
    mixed.extend_from_slice(b"\n-----BEGIN PRIVATE KEY-----\nAA==\n-----END PRIVATE KEY-----\n");
    assert!(selected_tls_config(&mixed).is_err());
}

#[test]
fn unselected_literal_and_uid_epoch_change_never_form_successful_search() {
    let account = expected_account();
    let identity = selected(&account, "fixture-password").unwrap();
    for unexpected in [
        "* OK [UIDVALIDITY 43] changed\r\n",
        "* 1 FETCH (BODY[] {8}\r\n",
    ] {
        let mut bad = case("initial");
        bad.turns[3].response = format!("{unexpected}{}", bad.turns[3].response);
        let mut session = GmailImapSession::open(MockStream::case(bad), &identity).unwrap();
        assert!(session.observe(None).is_err());
        assert_eq!(session.io.get_ref().count, 4);
    }
}

#[test]
fn selected_scope_refusal_prevents_actual_uid_search() {
    let account = expected_account();
    let identity = selected(&account, "fixture-password").unwrap();
    let mut session = GmailImapSession::open(MockStream::case(case("initial")), &identity).unwrap();
    assert!(session
        .observe_checked(None, &mut || Err(ImapError::Changed))
        .is_err());
    assert_eq!(session.io.get_ref().count, 3);
}

#[test]
fn actual_legacy_empty_mailbox_initial_reset_and_repeat_wire() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/gmail_imap_empty_legacy_wire.json"
    ))
    .unwrap();
    let account = expected_account();
    let identity = selected(&account, "fixture-password").unwrap();
    for (name, prior, expected) in [
        ("initial", None, Some("42:0")),
        ("reset", Some("41:999"), Some("42:0")),
        ("existing", Some("42:0"), None),
    ] {
        let case: Case = serde_json::from_value(fixture[name].clone()).unwrap();
        let mut session = GmailImapSession::open(MockStream::case(case), &identity).unwrap();
        let observed = session.observe(prior).unwrap();
        assert_eq!(observed.initial, name != "existing");
        assert!(observed.messages.is_empty());
        assert_eq!(observed.candidate_cursor.as_deref(), expected);
        session.logout().unwrap();
        assert!(session.io.get_ref().turns.is_empty());
    }
}
