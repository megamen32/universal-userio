//! Legacy EmailChannel read fixtures, using only a provider-free injected port.
//! The path import keeps this next-release slice independent of the current
//! core export table until the integration branch selects the common SDK.
#[path = "../src/email_read_adapter.rs"]
mod email_read_adapter;

use email_read_adapter::*;

type Date = &'static str;

#[derive(Debug, Eq, PartialEq)]
enum EmailReadRequest {
    Page { limit: u64 },
    One { uid: u32 },
}

fn row(uid: u32, sender: &str, body: &str, message_id: &str) -> EmailHistoryRow<Date> {
    EmailHistoryRow {
        uid,
        sender: sender.to_owned(),
        body: body.to_owned(),
        message_id: message_id.to_owned(),
        reply_to_message_id: None,
        date: None,
        attachments: Vec::new(),
    }
}

fn rows() -> Vec<EmailHistoryRow<Date>> {
    let mut first = row(
        7,
        "first@example.invalid",
        "first body",
        " \t<fixture@example.invalid> \r",
    );
    first.reply_to_message_id = Some("<parent@example.invalid>".into());
    first.date = Some("2026-01-01T12:30:00+00:00");
    first.attachments = vec![
        AttachmentDisplay {
            filename: "one.txt".into(),
            media_type: "text/plain".into(),
        },
        AttachmentDisplay {
            filename: "ignored.pdf".into(),
            media_type: "application/pdf".into(),
        },
    ];
    vec![
        first,
        row(8, "second@example.invalid", "second body", "bad"),
        row(
            9,
            "first@example.invalid",
            "another body",
            "<two@example.invalid>",
        ),
        row(10, "", "empty sender", ""),
        row(11, "first@example.invalid", "", "<one> <two>"),
    ]
}

#[derive(Default)]
struct Fixture {
    calls: Vec<EmailReadRequest>,
    fail: bool,
}
impl EmailReadEffects for Fixture {
    type Date = Date;
    type Error = &'static str;

    fn fetch_page(
        &mut self,
        EmailPageRequest { limit }: EmailPageRequest,
    ) -> Result<Vec<EmailHistoryRow<Date>>, Self::Error> {
        self.calls.push(EmailReadRequest::Page { limit });
        if self.fail {
            return Err("fixture unavailable");
        }
        Ok(rows()
            .into_iter()
            .take(usize::try_from(limit).unwrap_or(usize::MAX))
            .collect())
    }

    fn fetch_one(
        &mut self,
        EmailOneRequest { uid }: EmailOneRequest,
    ) -> Result<Option<EmailHistoryRow<Date>>, Self::Error> {
        self.calls.push(EmailReadRequest::One { uid });
        if self.fail {
            return Err("fixture unavailable");
        }
        Ok(rows().into_iter().find(|row| row.uid == uid))
    }
}

fn ids(messages: Vec<EmailChatMessage<Date>>) -> Vec<u32> {
    messages.into_iter().map(|message| message.id).collect()
}

#[test]
fn legacy_first_seen_chat_summaries_and_page_limit() {
    let mut effects = Fixture::default();
    let chats = list_chats(&mut effects).unwrap();
    assert_eq!(
        chats.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
        ["first@example.invalid", "second@example.invalid"]
    );
    for chat in chats {
        assert_eq!(chat.id, chat.title);
        assert_eq!(
            (chat.username, chat.kind, chat.unread_count),
            (None, "dm", 0)
        );
    }
    assert_eq!(effects.calls, [EmailReadRequest::Page { limit: 100 }]);
}

#[test]
fn legacy_history_keeps_order_case_sensitive_filter_and_slice() {
    let mut e = Fixture::default();
    assert_eq!(
        ids(read_chat(&mut e, "first@example.invalid", Some(1)).unwrap()),
        [7]
    );
    assert_eq!(
        ids(read_chat(&mut e, "first@example.invalid", Some(0)).unwrap()),
        [7, 9, 11]
    );
    assert_eq!(
        ids(read_chat(&mut e, "first@example.invalid", Some(-1)).unwrap()),
        [7, 9]
    );
    assert_eq!(
        ids(read_chat(&mut e, "first@example.invalid", Some(i64::MIN)).unwrap()),
        []
    );
    assert_eq!(
        ids(read_chat(&mut e, "first@example.invalid", Some(101)).unwrap()),
        [7, 9, 11]
    );
    assert_eq!(
        ids(read_chat(&mut e, "FIRST@example.invalid", None).unwrap()),
        []
    );
    assert_eq!(
        e.calls,
        [
            EmailReadRequest::Page { limit: 100 },
            EmailReadRequest::Page { limit: 100 },
            EmailReadRequest::Page { limit: 100 },
            EmailReadRequest::Page { limit: 100 },
            EmailReadRequest::Page { limit: 101 },
            EmailReadRequest::Page { limit: 100 }
        ]
    );
}

#[test]
fn legacy_exact_read_projects_only_first_attachment_and_no_other_effect() {
    let mut e = Fixture::default();
    let m = read_message(&mut e, "first@example.invalid", 7)
        .unwrap()
        .unwrap();
    assert_eq!(m.id, 7);
    assert_eq!(m.chat_id, "first@example.invalid");
    assert_eq!(m.sender_id.as_deref(), Some("first@example.invalid"));
    assert_eq!(m.text, "first body");
    assert_eq!(m.date, Some("2026-01-01T12:30:00+00:00"));
    assert_eq!(
        m.provider_message_id.as_deref(),
        Some("<fixture@example.invalid>")
    );
    assert_eq!(
        m.provider_reply_to_message_id.as_deref(),
        Some("<parent@example.invalid>")
    );
    assert_eq!(m.media_type.as_deref(), Some("text/plain"));
    assert_eq!(m.filename.as_deref(), Some("one.txt"));
    assert!(!m.out);
    assert_eq!(m.reply_to_msg_id, None);
    assert_eq!(m.caption, None);
    assert!(m.buttons.is_empty());
    assert_eq!(
        read_message(&mut e, "second@example.invalid", 7).unwrap(),
        None
    );
    assert_eq!(
        read_message(&mut e, "first@example.invalid", 99).unwrap(),
        None
    );
    let no_identity = read_message(&mut e, "first@example.invalid", 11)
        .unwrap()
        .unwrap();
    assert_eq!(no_identity.provider_message_id, None);
    assert_eq!(no_identity.text, "");
    assert_eq!(no_identity.media_type, None);
    assert_eq!(no_identity.filename, None);
    assert_eq!(
        e.calls,
        [
            EmailReadRequest::One { uid: 7 },
            EmailReadRequest::One { uid: 7 },
            EmailReadRequest::One { uid: 99 },
            EmailReadRequest::One { uid: 11 }
        ]
    );
}

#[test]
fn bound_effect_error_propagates_as_error_and_is_not_replayed() {
    let mut e = Fixture {
        calls: Vec::new(),
        fail: true,
    };
    assert_eq!(list_chats(&mut e), Err("fixture unavailable"));
    assert_eq!(
        read_chat(&mut e, "first@example.invalid", None),
        Err("fixture unavailable")
    );
    assert_eq!(
        read_message(&mut e, "first@example.invalid", 7),
        Err("fixture unavailable")
    );
    assert_eq!(
        e.calls,
        [
            EmailReadRequest::Page { limit: 100 },
            EmailReadRequest::Page { limit: 100 },
            EmailReadRequest::One { uid: 7 }
        ]
    );
}
