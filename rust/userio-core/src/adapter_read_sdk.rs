//! Private SDK JSON projection for typed next-release adapter reads.
//! The existing Python userio_adapter_sdk fields are the contract; no
//! dispatcher, provider selection, account authority or transport effect.
use crate::email_read_adapter::{EmailChatMessage, EmailChatSummary};
use serde_json::{json, Value};

/// The caller supplies the already-decoded UTC ISO date string, not an
/// arbitrary provider object. Keep email's existing UID and provider IDs.
pub(crate) fn email_sdk_message(message: &EmailChatMessage<String>) -> Value {
    json!({
        "chat_id": message.chat_id, "id": message.id, "text": message.text,
        "sender_id": message.sender_id, "date": message.date,
        "media_type": message.media_type, "filename": message.filename,
        "caption": message.caption, "buttons": message.buttons, "out": message.out,
        "reply_to_msg_id": message.reply_to_msg_id,
        "provider_message_id": message.provider_message_id,
        "provider_reply_to_message_id": message.provider_reply_to_message_id,
    })
}

pub(crate) fn email_sdk_summary(summary: &EmailChatSummary) -> Value {
    json!({
        "id": summary.id, "title": summary.title, "username": summary.username,
        "kind": summary.kind, "unread_count": summary.unread_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::whatsapp_read_adapter::{ChatMessage, ChatSummary};

    #[test]
    fn email_and_whatsapp_use_the_existing_sdk_fields_without_inventing_metadata() {
        let email = EmailChatMessage {
            chat_id: "example.invalid".into(),
            id: 7,
            text: "fictional".into(),
            sender_id: Some("example.invalid".into()),
            date: Some("2026-01-01T00:00:00+00:00".into()),
            media_type: Some("text/plain".into()),
            filename: Some("fixture.txt".into()),
            caption: None,
            buttons: vec![],
            out: false,
            reply_to_msg_id: None,
            provider_message_id: Some("<fictional>".into()),
            provider_reply_to_message_id: None,
        };
        let whatsapp = ChatMessage {
            chat_id: "fixture".into(),
            id: 8,
            text: "synthetic".into(),
            sender_id: "fixture".into(),
            out: true,
        };
        let email_value = email_sdk_message(&email);
        let whatsapp_value = whatsapp.to_sdk_value();
        assert_eq!(
            email_value.as_object().unwrap().keys().collect::<Vec<_>>(),
            whatsapp_value
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>()
        );
        assert_eq!(email_value["provider_message_id"], "<fictional>");
        assert_eq!(email_value["date"], "2026-01-01T00:00:00+00:00");
        assert_eq!(email_value["filename"], "fixture.txt");
        assert!(whatsapp_value["provider_message_id"].is_null());
        assert!(whatsapp_value["date"].is_null());

        let summary = EmailChatSummary {
            id: "email".into(),
            title: "email".into(),
            username: None,
            kind: "dm",
            unread_count: 0,
        };
        let whatsapp_summary = ChatSummary {
            id: "whatsapp".into(),
        };
        assert_eq!(
            email_sdk_summary(&summary)
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            whatsapp_summary
                .to_sdk_value()
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>()
        );
    }
}
