//! Real native Himalaya port exercised with fictional JSON stdout only.
use serde_json::{json, Value};
use std::time::Duration;
use userio_core::native_himalaya_read::*;

#[derive(Debug, Eq, PartialEq)]
enum Call { Snapshot, Envelopes(Vec<u32>), Body(u32) }

#[derive(Default)]
struct FixtureRunner {
    calls: Vec<Call>,
    bad: &'static str,
}

impl BoundHimalayaReadRunner for FixtureRunner {
    fn invoke(&mut self, invocation: HimalayaReadInvocation<'_>)
        -> Result<Vec<u8>, HimalayaCommandFailure>
    {
        assert_eq!(invocation.executable(), HIMALAYA_READ_EXECUTABLE);
        assert_eq!(invocation.timeout(), Duration::from_secs(30));
        let payload = match invocation.operation() {
            HimalayaReadOperation::Snapshot => {
                self.calls.push(Call::Snapshot);
                if self.bad == "invalid-uid" {
                    json!({"uid_mode":true,"ids":[{"id":true}]})
                } else {
                    json!({"uid_mode":self.bad!="sequence","ids":[{"id":1},{"id":3},{"id":2}]})
                }
            }
            HimalayaReadOperation::Envelopes(uids) => {
                self.calls.push(Call::Envelopes(uids.to_vec()));
                let mut rows: Vec<Value> = uids.iter().rev().map(|uid| {
                    let id = if *uid == 1 { "<durable-anchor>".to_owned() } else { format!("<m{uid}>") };
                    json!({"uid":uid,"envelope":{"message_id":id,
                        "from":["Fixture <sender@example.invalid>"],
                        "subject":" Subject ","in_reply_to":" <parent@example.invalid>"}})
                }).collect();
                if self.bad == "unexpected" { rows.push(json!({"uid":99,"envelope":{}})); }
                if self.bad == "duplicate" { rows.push(rows[0].clone()); }
                if self.bad == "invalid-envelope" {
                    rows[0]["envelope"]["message_id"] = json!({"not":"a string"});
                }
                json!({"messages":rows})
            }
            HimalayaReadOperation::Body(uid) => {
                self.calls.push(Call::Body(uid));
                if self.bad == "body-timeout" && uid == 3 { return Err(HimalayaCommandFailure::Timeout); }
                if self.bad == "invalid-json" { return Ok(b"not-json".to_vec()); }
                if uid == 2 {
                    json!({"parts":[{"body":{"Text":" \u{001c}body-2 "}},{"body":" extra "},{"body":{"Html":"ignored"}}],
                           "text_body":[0,true,-1,99],"html_body":[2]})
                } else {
                    json!({"parts":[{"body":" <!DOCTYPE  HTML><p> First&nbsp;  word </p><div> second </div> "}],"text_body":[0]})
                }
            }
        };
        Ok(serde_json::to_vec(&payload).unwrap())
    }
}

#[derive(Default)]
struct FixtureDecoder {
    html_calls: usize,
}

impl HimalayaDisplayDecoder for FixtureDecoder {
    fn sender_address(&mut self, sender: &str) -> Result<Option<String>, HimalayaDisplayDecodeError> {
        assert_eq!(sender, "Fixture <sender@example.invalid>");
        Ok(Some("sender@example.invalid".into()))
    }
    fn visible_html(&mut self, html: &str) -> Result<String, HimalayaDisplayDecodeError> {
        assert_eq!(html, "<!DOCTYPE  HTML><p> First&nbsp;  word </p><div> second </div>");
        self.html_calls += 1;
        Ok("\n First\u{00a0}  word \n\n second \n".into())
    }
}

fn request() -> GmailPollRequest<'static> {
    GmailPollRequest {
        cursor: Some("deleted-cursor"),
        limit: 10,
        snapshot_size: 100,
        known_message_ids: &[" <durable-anchor>"],
        mailbox_address: "fixture@example.invalid",
    }
}

#[test]
fn native_port_reads_exact_snapshot_envelope_and_body_plan() {
    let mut runner = FixtureRunner::default();
    let mut decoder = FixtureDecoder::default();
    let result = {
        let mut port = NativeHimalayaRead::from_existing_binding(Some(&mut runner), Some(&mut decoder)).unwrap();
        port.poll(request(), || Duration::ZERO).unwrap()
    };
    assert_eq!(result.cursor.as_deref(), Some("m3"));
    assert_eq!(result.messages.len(), 2);
    assert_eq!(result.messages[0], GmailReadMessage {
        message_id:"m2".into(), fetch_id:"2".into(), sender:"sender@example.invalid".into(),
        body:"body-2\n\nextra".into(), subject:"Subject".into(),
        mailbox_address:"fixture@example.invalid".into(), reply_to:"parent@example.invalid".into(),
    });
    assert_eq!(result.messages[1].body, "First word\nsecond");
    assert_eq!(decoder.html_calls, 1);
    assert_eq!(runner.calls, vec![Call::Snapshot,Call::Envelopes(vec![3]),
        Call::Envelopes(vec![2,1]),Call::Body(2),Call::Body(3)]);
}

#[test]
fn invalid_uid_or_foreign_envelope_never_reads_bodies() {
    for (bad, expected) in [
        ("sequence",HimalayaReadError::InvalidSnapshot),
        ("invalid-uid",HimalayaReadError::InvalidUid),
        ("unexpected",HimalayaReadError::UnexpectedUid),
        ("duplicate",HimalayaReadError::UnexpectedUid),
        ("invalid-envelope",HimalayaReadError::InvalidEnvelope),
    ] {
        let mut runner = FixtureRunner {bad,..Default::default()};
        let mut decoder = FixtureDecoder::default();
        let result = NativeHimalayaRead::from_existing_binding(Some(&mut runner),Some(&mut decoder))
            .unwrap().poll(request(),|| Duration::ZERO);
        assert_eq!(result,Err(GmailSdkPollError::Poll(GmailPollError::Effect(expected))));
        assert!(!runner.calls.iter().any(|call| matches!(call,Call::Body(_))));
    }
}

#[test]
fn unbound_runner_or_decoder_and_failed_body_are_not_successful_poll() {
    let mut runner = FixtureRunner::default();
    let mut decoder = FixtureDecoder::default();
    assert!(matches!(NativeHimalayaRead::<FixtureRunner,FixtureDecoder>::from_existing_binding(None,Some(&mut decoder)),
        Err(GmailSdkPollError::Unbound)));
    assert!(matches!(NativeHimalayaRead::<FixtureRunner,FixtureDecoder>::from_existing_binding(Some(&mut runner),None),
        Err(GmailSdkPollError::Unbound)));
    assert!(runner.calls.is_empty());
    assert_eq!(
        HimalayaReadError::Command { kind:HimalayaReadKind::Fetch,
            failure:HimalayaCommandFailure::NonzeroExit(7) }.to_string(),
        "himalaya operation=fetch reason=nonzero_exit exit_code=7"
    );
    for (bad, failure) in [
        ("body-timeout",HimalayaCommandFailure::Timeout),
        ("invalid-json",HimalayaCommandFailure::InvalidResponse),
    ] {
        let mut runner=FixtureRunner {bad,..Default::default()};
        let mut decoder=FixtureDecoder::default();
        let result=NativeHimalayaRead::from_existing_binding(Some(&mut runner),Some(&mut decoder))
            .unwrap().poll(request(),|| Duration::ZERO);
        assert_eq!(result,Err(GmailSdkPollError::Poll(GmailPollError::Effect(
            HimalayaReadError::Command {kind:HimalayaReadKind::Read,failure}))));
        assert!(runner.calls.contains(&Call::Body(2)));
        if bad=="body-timeout" { assert_eq!(runner.calls.last(),Some(&Call::Body(3))); }
    }
}
