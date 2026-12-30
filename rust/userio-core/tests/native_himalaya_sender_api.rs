//! Canonical sender display and actual native Gmail port with a fake runner.
use serde_json::{json, Value};
use std::time::Duration;
use userio_core::native_himalaya_read::*;
use userio_core::native_himalaya_sender::{canonical_sender_address, CanonicalPlainHimalayaDecoder, CanonicalHimalayaDecoder};

#[test]
fn canonical_subset_matches_shared_legacy_oracle_and_never_guesses_complex_forms() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/himalaya_sender_canonical_v1.json")).unwrap();
    for row in fixture["accepted"].as_array().unwrap() {
        let input = row["input"].as_str().unwrap();
        let expected = row["expected"].as_str().map(str::to_owned);
        assert_eq!(canonical_sender_address(input).unwrap(), expected);
    }
    for input in fixture["unsupported"].as_array().unwrap() {
        assert!(canonical_sender_address(input.as_str().unwrap()).is_err());
    }
}

struct FixtureRunner<'a> {
    sender: &'a str,
    html: Option<&'a str>,
    calls: Vec<&'static str>,
}

impl BoundHimalayaReadRunner for FixtureRunner<'_> {
    fn invoke(&mut self, invocation: HimalayaReadInvocation<'_>)
        -> Result<Vec<u8>, HimalayaCommandFailure>
    {
        let payload = match invocation.operation() {
            HimalayaReadOperation::Snapshot => {
                self.calls.push("snapshot");
                json!({"uid_mode":true,"ids":[{"id":1}]})
            }
            HimalayaReadOperation::Envelopes(uids) => {
                assert_eq!(uids,&[1]);
                self.calls.push("envelopes");
                json!({"messages":[{"uid":1,"envelope":{"message_id":"<fixture-id>",
                    "from":[self.sender],"subject":" Fixture ","in_reply_to":"<parent>"}}]})
            }
            HimalayaReadOperation::Body(uid) => {
                assert_eq!(uid,1);
                self.calls.push("body");
                if let Some(html) = self.html {
                    json!({"parts":[{"body":html}],"html_body":[0]})
                } else {
                    json!({"parts":[{"body":" fixture body "}],"text_body":[0]})
                }
            }
        };
        Ok(serde_json::to_vec(&payload).unwrap())
    }
}

fn request() -> GmailPollRequest<'static> {
    GmailPollRequest { cursor:None,limit:10,snapshot_size:100,
        known_message_ids:&[],mailbox_address:"fixture@example.invalid" }
}

#[test]
fn concrete_plain_decoder_preserves_sender_and_existing_id_fallback_in_native_port() {
    for (sender,expected) in [
        ("Фикстура 🚀 <почта@пример.рф>","почта@пример.рф"),
        ("","fixture-id"),
    ] {
        let mut runner=FixtureRunner {sender,html:None,calls:vec![]};
        let mut decoder=CanonicalPlainHimalayaDecoder;
        let result=NativeHimalayaRead::from_existing_binding(Some(&mut runner),Some(&mut decoder))
            .unwrap().poll(request(),|| Duration::ZERO).unwrap();
        assert_eq!(result.cursor.as_deref(),Some("fixture-id"));
        assert_eq!(result.messages,vec![GmailReadMessage {
            message_id:"fixture-id".into(),fetch_id:"1".into(),sender:expected.into(),
            body:"fixture body".into(),subject:"Fixture".into(),
            mailbox_address:"fixture@example.invalid".into(),reply_to:"parent".into(),
        }]);
        assert_eq!(runner.calls,vec!["snapshot","envelopes","body"]);
    }
}

#[test]
fn unsupported_sender_and_html_are_unavailable_not_approximated_or_partial_success() {
    let mut runner=FixtureRunner {sender:"bad..local@example.invalid",html:None,calls:vec![]};
    let mut decoder=CanonicalPlainHimalayaDecoder;
    let result=NativeHimalayaRead::from_existing_binding(Some(&mut runner),Some(&mut decoder))
        .unwrap().poll(request(),|| Duration::ZERO);
    assert_eq!(result,Err(GmailSdkPollError::Poll(GmailPollError::Effect(HimalayaReadError::AddressDecode))));
    assert_eq!(runner.calls,vec!["snapshot","envelopes"]);
    let mut runner=FixtureRunner {sender:"fixture@example.invalid",html:Some("<p>Fixture <b>text</b></p>"),calls:vec![]};
    let result=NativeHimalayaRead::from_existing_binding(Some(&mut runner),Some(&mut decoder))
        .unwrap().poll(request(),|| Duration::ZERO);
    assert_eq!(result,Err(GmailSdkPollError::Poll(GmailPollError::Effect(HimalayaReadError::HtmlDecode))));
    assert_eq!(runner.calls,vec!["snapshot","envelopes","body"]);
}


#[test]
fn bounded_html_decoder_matches_legacy_body_at_actual_native_read_port() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/himalaya_html_bounded_v1.json")).unwrap();
    for row in fixture["accepted"].as_array().unwrap() {
        let html = row["input"].as_str().unwrap();
        let expected = row["expected"].as_str().unwrap();
        let mut runner = FixtureRunner { sender:"fixture@example.invalid", html:Some(html), calls:vec![] };
        let mut decoder = CanonicalHimalayaDecoder;
        let result=NativeHimalayaRead::from_existing_binding(Some(&mut runner),Some(&mut decoder))
            .unwrap().poll(request(),|| Duration::ZERO).unwrap();
        assert_eq!(result.cursor.as_deref(),Some("fixture-id"));
        assert_eq!(result.messages,vec![GmailReadMessage {
            message_id:"fixture-id".into(),fetch_id:"1".into(),sender:"fixture@example.invalid".into(),
            body:expected.into(),subject:"Fixture".into(),
            mailbox_address:"fixture@example.invalid".into(),reply_to:"parent".into(),
        }], "{html}");
        assert_eq!(runner.calls,vec!["snapshot","envelopes","body"]);
    }
}

#[test]
fn unsupported_html_does_not_return_partial_message_or_raw_markup() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/himalaya_html_bounded_v1.json")).unwrap();
    for row in fixture["unsupported"].as_array().unwrap() {
        let mut runner = FixtureRunner {sender:"fixture@example.invalid",html:Some(row.as_str().unwrap()),calls:vec![]};
        let mut decoder = CanonicalHimalayaDecoder;
        let result=NativeHimalayaRead::from_existing_binding(Some(&mut runner),Some(&mut decoder))
            .unwrap().poll(request(),|| Duration::ZERO);
        assert_eq!(result,Err(GmailSdkPollError::Poll(GmailPollError::Effect(HimalayaReadError::HtmlDecode))));
        assert_eq!(runner.calls,vec!["snapshot","envelopes","body"]);
    }
}
