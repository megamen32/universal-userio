//! External library consumer of the real native adapter API. Fictional
//! decoded mailbox rows and a fake typed read port; no provider or authority.
use serde_json::{json, Value};
use userio_core::native_email_read::{
    AttachmentDisplay, EmailHistoryRow, EmailOneRequest, EmailPageRequest, EmailReadEffects,
    EmailSdkError, EmailSdkRead, NativeEmailRead,
};

#[derive(Debug, PartialEq, Eq)]
enum Call {
    Page(u64),
    One(u32),
}

#[derive(Default)]
struct FixturePort {
    rows: Vec<EmailHistoryRow<String>>,
    calls: Vec<Call>,
    fail: bool,
}

impl EmailReadEffects for FixturePort {
    type Date = String;
    type Error = &'static str;

    fn fetch_page(
        &mut self,
        request: EmailPageRequest,
    ) -> Result<Vec<EmailHistoryRow<String>>, Self::Error> {
        self.calls.push(Call::Page(request.limit));
        if self.fail {
            Err("fixture unavailable")
        } else {
            Ok(self.rows.clone())
        }
    }

    fn fetch_one(
        &mut self,
        request: EmailOneRequest,
    ) -> Result<Option<EmailHistoryRow<String>>, Self::Error> {
        self.calls.push(Call::One(request.uid));
        if self.fail {
            Err("fixture unavailable")
        } else {
            Ok(self.rows.iter().find(|row| row.uid == request.uid).cloned())
        }
    }
}

fn row(uid: u32, sender: &str, body: &str) -> EmailHistoryRow<String> {
    EmailHistoryRow {
        uid,
        sender: sender.into(),
        body: body.into(),
        message_id: " <fixture@example.invalid> ".into(),
        reply_to_message_id: Some("<parent@example.invalid>".into()),
        date: Some("2026-01-01T10:00:00+00:00".into()),
        attachments: vec![
            AttachmentDisplay {
                filename: "fixture.txt".into(),
                media_type: "text/plain".into(),
            },
            AttachmentDisplay {
                filename: "second.txt".into(),
                media_type: "text/plain".into(),
            },
        ],
    }
}

fn first_message() -> Value {
    json!({
        "chat_id":"first@example.invalid","id":7,"text":"first body",
        "sender_id":"first@example.invalid","date":"2026-01-01T10:00:00+00:00",
        "media_type":"text/plain","filename":"fixture.txt","caption":null,
        "buttons":[],"out":false,"reply_to_msg_id":null,
        "provider_message_id":"<fixture@example.invalid>",
        "provider_reply_to_message_id":"<parent@example.invalid>"
    })
}

#[test]
fn native_bound_port_serves_existing_sdk_shapes_and_exact_read_effects() {
    let mut port = FixturePort {
        rows: vec![
            row(7, "first@example.invalid", "first body"),
            row(8, "second@example.invalid", "other body"),
            row(9, "first@example.invalid", "later body"),
        ],
        ..Default::default()
    };
    {
        let mut adapter = NativeEmailRead::from_existing_port(Some(&mut port)).unwrap();
        assert_eq!(
            adapter.execute(EmailSdkRead::ListChats).unwrap(),
            json!([
                {"id":"first@example.invalid","title":"first@example.invalid","username":null,"kind":"dm","unread_count":0},
                {"id":"second@example.invalid","title":"second@example.invalid","username":null,"kind":"dm","unread_count":0}
            ])
        );
        assert_eq!(
            adapter.execute(EmailSdkRead::History {peer:"first@example.invalid",limit:Some(-1)}).unwrap(),
            json!([first_message()])
        );
        assert_eq!(
            adapter.execute(EmailSdkRead::Message {peer:"second@example.invalid",uid:7}).unwrap(),
            Value::Null
        );
        assert_eq!(
            adapter.execute(EmailSdkRead::Message {peer:"first@example.invalid",uid:7}).unwrap(),
            first_message()
        );
        assert_eq!(
            adapter.execute(EmailSdkRead::Message {peer:"first@example.invalid",uid:99}).unwrap(),
            Value::Null
        );
    }
    assert_eq!(
        port.calls,
        vec![Call::Page(100),Call::Page(100),Call::One(7),Call::One(7),Call::One(99)]
    );
}

#[test]
fn unbound_or_failed_read_is_not_empty_success_or_alternate_transport() {
    assert!(matches!(
        NativeEmailRead::<FixturePort>::from_existing_port(None),
        Err(EmailSdkError::Unbound)
    ));
    let mut port = FixturePort { fail: true, ..Default::default() };
    {
        let mut adapter = NativeEmailRead::from_existing_port(Some(&mut port)).unwrap();
        assert_eq!(
            adapter.execute(EmailSdkRead::ListChats),
            Err(EmailSdkError::Effect("fixture unavailable"))
        );
        assert_eq!(
            adapter.execute(EmailSdkRead::Message {peer:"first@example.invalid",uid:7}),
            Err(EmailSdkError::Effect("fixture unavailable"))
        );
    }
    assert_eq!(port.calls,vec![Call::Page(100),Call::One(7)]);
}
