use super::*;
use mailparse::{parse_mail, MailHeaderMap};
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
    status: String,
}
struct Mock {
    input: VecDeque<u8>,
    turns: VecDeque<Turn>,
    written: Vec<u8>,
    data: Vec<u8>,
}
impl Mock {
    fn case(case: Case) -> Self {
        Self {
            input: case.greeting.into_bytes().into(),
            turns: case.turns.into(),
            written: Vec::new(),
            data: Vec::new(),
        }
    }
}
impl Read for Mock {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.input.len());
        for b in &mut buf[..n] {
            *b = self.input.pop_front().unwrap();
        }
        Ok(n)
    }
}
impl Write for Mock {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.written.extend_from_slice(buf);
        let turn = self.turns.front().expect("unplanned SMTP command");
        let body = turn.command == "<DATA>";
        if if body {
            self.written.ends_with(b"\r\n.\r\n")
        } else {
            self.written.ends_with(b"\r\n")
        } {
            let turn = self.turns.pop_front().unwrap();
            if body {
                self.data = self.written.clone();
            } else {
                assert_eq!(self.written, format!("{}\r\n", turn.command).as_bytes());
            }
            self.written.clear();
            self.input.extend(turn.response.into_bytes());
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn fixture() -> serde_json::Value {
    serde_json::from_str(include_str!(
        "../tests/fixtures/gmail_smtp_legacy_wire.json"
    ))
    .unwrap()
}
fn identity() -> SelectedSmtpIdentity<'static> {
    SelectedSmtpIdentity::from_selected_config(
        "fixture-owner",
        "fixture-account",
        "fixture-gmail",
        "himalaya:fixture-gmail",
        "fixture-gmail",
        "fixture@gmail.invalid",
        "fixture@gmail.invalid",
        "smtp.gmail.com",
        587,
        true,
        true,
        "fixture-password",
    )
    .unwrap()
}
fn draft<'a>(
    identity: &'a SelectedSmtpIdentity<'_>,
    fixture: &'a serde_json::Value,
) -> PreparedSmtpReply<'a> {
    let d = &fixture["draft"];
    PreparedSmtpReply::from_bound_reply(
        identity,
        "fixture-owner",
        "fixture-account",
        d["action_id"].as_str().unwrap(),
        d["peer"].as_str().unwrap(),
        d["source_message_id"].as_str().unwrap(),
        d["subject"].as_str().unwrap(),
        d["body"].as_str().unwrap(),
    )
    .unwrap()
}
#[test]
fn actual_legacy_named_reply_and_smtp_accepted_rejected_unknown() {
    let fixture = fixture();
    let selected = identity();
    let draft = draft(&selected, &fixture);
    for mode in ["accepted", "rejected", "lost"] {
        let case: Case = serde_json::from_value(fixture["cases"][mode].clone()).unwrap();
        assert_eq!(case.status, if mode == "lost" { "unknown" } else { mode });
        let mut verify = || Ok(());
        let stream = starttls_phase(Mock::case(case), &mut verify).unwrap();
        let (outcome, stream) = submit_secure(stream, &selected, &draft, &mut verify);
        match mode {
            "accepted" => {
                let SubmissionOutcome::Accepted(ack) = outcome else {
                    panic!("not accepted")
                };
                assert_eq!(
                    format!("<{}>", ack.message_id),
                    fixture["headers"]["message_id"].as_str().unwrap()
                );
                assert!(stream.turns.is_empty());
            }
            "rejected" => assert!(matches!(outcome, SubmissionOutcome::Rejected)),
            _ => assert!(matches!(outcome, SubmissionOutcome::Unknown)),
        }
        let raw = stream.data.strip_suffix(b".\r\n").unwrap();
        let mail = parse_mail(raw).unwrap();
        for (header, field) in [
            ("From", "from"),
            ("To", "to"),
            ("Subject", "subject"),
            ("Message-ID", "message_id"),
            ("In-Reply-To", "in_reply_to"),
            ("References", "references"),
        ] {
            assert_eq!(
                mail.headers.get_first_value(header).unwrap(),
                fixture["headers"][field].as_str().unwrap()
            );
        }
        assert_eq!(
            mail.get_body()
                .unwrap()
                .replace("\r\n", "\n")
                .replace('\r', "\n"),
            fixture["headers"]["body"].as_str().unwrap()
        );
    }
}
#[test]
fn starttls_and_identity_mismatch_refuse_before_submission_and_quit_failure_does_not_erase_acceptance(
) {
    let fixture = fixture();
    let selected = identity();
    let draft = draft(&selected, &fixture);
    assert!(PreparedSmtpReply::from_bound_reply(
        &selected,
        "foreign",
        "fixture-account",
        "action_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "recipient@example.invalid",
        "source@example.invalid",
        "Re: fixture",
        "body"
    )
    .is_err());
    let mut missing: Case = serde_json::from_value(fixture["cases"]["accepted"].clone()).unwrap();
    missing.turns[0].response = "250 fictional no tls\r\n".into();
    assert!(starttls_phase(Mock::case(missing), &mut || Ok(())).is_err());
    let mut lost_quit: Case = serde_json::from_value(fixture["cases"]["accepted"].clone()).unwrap();
    lost_quit.turns.last_mut().unwrap().response.clear();
    let stream = starttls_phase(Mock::case(lost_quit), &mut || Ok(())).unwrap();
    let (outcome, _) = submit_secure(stream, &selected, &draft, &mut || Ok(()));
    assert!(matches!(outcome, SubmissionOutcome::Accepted(_)));
}
#[test]
fn selected_smtp_certificate_only_no_default_or_insecure_fallback() {
    let ca = include_bytes!("../../userio-provider-http/tests/fixtures/semantic_fictional_ca.pem");
    assert!(crate::gmail_tls_context::selected_tls_config(ca).is_ok());
    assert!(crate::gmail_tls_context::selected_tls_config(b"").is_err());
}
