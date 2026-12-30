//! Ordinary Telegram SDK read-side presentation, separate from the existing
//! native grammers history contract. Inputs are already selected ordinary
//! provider display facts; no session, peer resolution, credential, callback,
//! acknowledgement or mutation is constructed here.
//! The caller retains the provider effect and all admission/ownership checks.

use serde_json::{json, Value};

/// Existing SDK ChatId is a numeric or string value. Preserve it as supplied;
/// no parsing, normalization, mapping, or identity selection is done here.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ChatId {
    Number(i64),
    Text(String),
}

impl ChatId {
    fn to_value(&self) -> Value {
        match self {
            Self::Number(id) => json!(id),
            Self::Text(id) => json!(id),
        }
    }

    fn display(&self) -> String {
        match self {
            Self::Number(id) => id.to_string(),
            Self::Text(id) => id.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DialogFacts {
    pub(crate) id: ChatId,
    pub(crate) dialog_title: Option<String>,
    pub(crate) entity_title: Option<String>,
    pub(crate) first_name: Option<String>,
    pub(crate) username: Option<String>,
    pub(crate) broadcast: bool,
    pub(crate) megagroup: bool,
    pub(crate) group: bool,
    pub(crate) unread_count: i64,
}

pub(crate) fn project_dialog(facts: &DialogFacts) -> Value {
    // Existing TelegramAPI._chat_summary uses Python or on these display
    // values, without stripping a nonempty string, then the displayed ID.
    let title = [
        facts.dialog_title.as_deref(),
        facts.entity_title.as_deref(),
        facts.first_name.as_deref(),
        facts.username.as_deref(),
    ]
    .into_iter()
    .flatten()
    .find(|value| !value.is_empty())
    .map(str::to_owned)
    .unwrap_or_else(|| facts.id.display());
    let kind = if facts.broadcast {
        "channel"
    } else if facts.megagroup || facts.group {
        "group"
    } else {
        "user"
    };
    json!({
        "id": facts.id.to_value(), "title": title, "username": facts.username,
        "kind": kind, "unread_count": facts.unread_count.max(0),
    })
}

/// The ordinary raw message path, rather than a previously constructed SDK
/// ChatMessage. The caller preserves that existing DTO directly. Dates and
/// display button labels are supplied by their existing projections; this
/// lane does not interpret callback data or change timestamp representation.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MessageFacts {
    pub(crate) id: i64,
    pub(crate) message: Option<String>,
    pub(crate) text: Option<String>,
    pub(crate) sender_id: Option<ChatId>,
    pub(crate) prepared_date: Value,
    pub(crate) document_mime: Option<String>,
    pub(crate) file_mime: Option<String>,
    pub(crate) has_photo: bool,
    pub(crate) filename: Option<String>,
    pub(crate) caption: Option<String>,
    pub(crate) prepared_button_labels: Vec<Vec<String>>,
    pub(crate) out: bool,
    pub(crate) reply_to_msg_id: Option<i64>,
}

/// The same already-observed MIME presentation for SDK messages and downloaded media.
/// Empty file MIME remains empty unless a photo requires the legacy JPEG default.
pub(crate) fn media_type<'a>(document: Option<&'a str>, file: Option<&'a str>, has_photo: bool) -> Option<&'a str> {
    let mime = document.filter(|value| !value.is_empty()).or(file);
    if has_photo && mime.is_none_or(str::is_empty) { Some("image/jpeg") } else { mime }
}

pub(crate) fn project_message(chat: &ChatId, facts: &MessageFacts, fallback_text: &str) -> Value {
    let text = [facts.message.as_deref(), facts.text.as_deref()]
        .into_iter()
        .flatten()
        .find(|value| !value.is_empty())
        .unwrap_or(fallback_text);
    let media_type = media_type(facts.document_mime.as_deref(), facts.file_mime.as_deref(), facts.has_photo);
    json!({
        "chat_id": chat.to_value(), "id": facts.id, "text": text,
        "sender_id": facts.sender_id.as_ref().map(ChatId::to_value),
        "date": facts.prepared_date,
        "media_type": media_type, "filename": facts.filename, "caption": facts.caption,
        "buttons": facts.prepared_button_labels, "out": facts.out,
        "reply_to_msg_id": facts.reply_to_msg_id,
        // Existing raw Telegram SDK constructor does not populate these.
        "provider_message_id": null, "provider_reply_to_message_id": null,
    })
}

/// Typed read intents mirroring SDK get_messages, with None meaning the
/// limit keyword is omitted, rather than substituting a default or zero.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ReadQuery {
    Recent { chat: ChatId, limit: Option<i64> },
    Exact { chat: ChatId, message_id: i64 },
}

/// Ordinary provider read response forms before SDK display projection.
/// Missing raw messages are None. No provider callback or session is exposed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ReadReply {
    Absent,
    One(MessageFacts),
    Many(Vec<Option<MessageFacts>>),
}

/// Already-admitted provider read port. No actual provider transport
/// implementation is introduced here.
pub(crate) trait ReadPort {
    type Error;
    fn fetch(&mut self, query: ReadQuery) -> Result<ReadReply, Self::Error>;
}

pub(crate) fn read_recent<T: ReadPort>(
    port: &mut T,
    chat: ChatId,
    limit: Option<i64>,
) -> Result<Vec<Value>, T::Error> {
    let reply = port.fetch(ReadQuery::Recent {
        chat: chat.clone(),
        limit,
    })?;
    let messages = match reply {
        ReadReply::Absent => Vec::new(),
        ReadReply::One(message) => vec![project_message(&chat, &message, "")],
        ReadReply::Many(messages) => messages
            .into_iter()
            .flatten()
            .map(|message| project_message(&chat, &message, ""))
            .collect(),
    };
    Ok(messages)
}

pub(crate) fn read_one<T: ReadPort>(
    port: &mut T,
    chat: ChatId,
    message_id: i64,
) -> Result<Option<Value>, T::Error> {
    let reply = port.fetch(ReadQuery::Exact {
        chat: chat.clone(),
        message_id,
    })?;
    let message = match reply {
        ReadReply::Absent => None,
        ReadReply::One(message) => Some(message),
        // Legacy read_message takes the first element only; an absent first
        // element must not fall through to a later result.
        ReadReply::Many(messages) => messages.into_iter().next().flatten(),
    };
    Ok(message.map(|message| project_message(&chat, &message, "")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn chat() -> ChatId {
        ChatId::Number(-100123)
    }
    fn raw(id: i64) -> MessageFacts {
        MessageFacts {
            id,
            ..MessageFacts::default()
        }
    }

    #[test]
    fn dialog_title_priority_kind_and_unread_defaults() {
        let facts = DialogFacts {
            id: chat(),
            dialog_title: Some("dialog".into()),
            entity_title: Some("entity".into()),
            first_name: Some("first".into()),
            username: Some("user".into()),
            broadcast: true,
            megagroup: true,
            group: true,
            unread_count: -7,
        };
        assert_eq!(
            project_dialog(&facts),
            json!({
                "id":-100123,"title":"dialog","username":"user","kind":"channel","unread_count":0
            })
        );
        let missing_dialog = DialogFacts {
            dialog_title: Some("".into()),
            broadcast: false,
            unread_count: 3,
            ..facts.clone()
        };
        assert_eq!(project_dialog(&missing_dialog)["title"], "entity");
        assert_eq!(project_dialog(&missing_dialog)["kind"], "group");
        let first = DialogFacts {
            entity_title: None,
            ..missing_dialog.clone()
        };
        assert_eq!(project_dialog(&first)["title"], "first");
        let user = DialogFacts {
            first_name: None,
            megagroup: false,
            group: false,
            ..first
        };
        assert_eq!(project_dialog(&user)["title"], "user");
        assert_eq!(project_dialog(&user)["kind"], "user");
        let fallback = DialogFacts {
            username: None,
            ..user
        };
        assert_eq!(project_dialog(&fallback)["title"], "-100123");
        assert_eq!(project_dialog(&fallback)["unread_count"], 3);
    }

    #[test]
    fn message_text_mime_and_existing_display_details_are_preserved() {
        let facts = MessageFacts {
            id: 8,
            message: Some("primary".into()),
            text: Some("secondary".into()),
            sender_id: Some(ChatId::Number(12)),
            prepared_date: json!("fixture-date"),
            document_mime: Some("application/pdf".into()),
            file_mime: Some("text/plain".into()),
            has_photo: true,
            filename: Some("fixture.pdf".into()),
            caption: Some("caption".into()),
            prepared_button_labels: vec![vec!["already-projected label".into()]],
            out: true,
            reply_to_msg_id: Some(7),
        };
        assert_eq!(
            project_message(&chat(), &facts, "fallback"),
            json!({
                "chat_id":-100123,"id":8,"text":"primary","sender_id":12,"date":"fixture-date",
                "media_type":"application/pdf","filename":"fixture.pdf","caption":"caption",
                "buttons":[["already-projected label"]],"out":true,"reply_to_msg_id":7,
                "provider_message_id":null,"provider_reply_to_message_id":null
            })
        );
        let next = MessageFacts {
            message: Some("".into()),
            document_mime: Some("".into()),
            ..facts.clone()
        };
        let value = project_message(&chat(), &next, "fallback");
        assert_eq!(value["text"], "secondary");
        assert_eq!(value["media_type"], "text/plain");
        let photo = MessageFacts {
            text: None,
            file_mime: Some("".into()),
            ..next
        };
        let value = project_message(&chat(), &photo, "fallback");
        assert_eq!(value["text"], "fallback");
        assert_eq!(value["media_type"], "image/jpeg");
        let no_photo = MessageFacts {
            has_photo: false,
            ..photo
        };
        assert_eq!(project_message(&chat(), &no_photo, "")["media_type"], "");
        assert_eq!(
            project_message(&chat(), &raw(0), "")["media_type"],
            Value::Null
        );
    }

    struct FixturePort {
        queries: Vec<ReadQuery>,
        replies: VecDeque<Result<ReadReply, &'static str>>,
    }
    impl ReadPort for FixturePort {
        type Error = &'static str;
        fn fetch(&mut self, query: ReadQuery) -> Result<ReadReply, Self::Error> {
            self.queries.push(query);
            self.replies
                .pop_front()
                .expect("exactly one fixture response")
        }
    }

    #[test]
    fn recent_read_preserves_none_vs_zero_limit_and_response_shape() {
        let mut port = FixturePort {
            queries: vec![],
            replies: vec![
                Ok(ReadReply::Many(vec![
                    None,
                    Some(raw(1)),
                    Some(raw(2)),
                    None,
                ])),
                Ok(ReadReply::One(raw(3))),
                Ok(ReadReply::Absent),
            ]
            .into(),
        };
        let received = read_recent(&mut port, chat(), None).unwrap();
        assert_eq!(
            received
                .iter()
                .map(|message| message["id"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(read_recent(&mut port, chat(), Some(0)).unwrap()[0]["id"], 3);
        assert!(read_recent(&mut port, chat(), Some(100))
            .unwrap()
            .is_empty());
        assert_eq!(
            port.queries,
            vec![
                ReadQuery::Recent {
                    chat: chat(),
                    limit: None
                },
                ReadQuery::Recent {
                    chat: chat(),
                    limit: Some(0)
                },
                ReadQuery::Recent {
                    chat: chat(),
                    limit: Some(100)
                },
            ]
        );
    }

    #[test]
    fn single_read_takes_first_item_only_and_propagates_error_without_retry() {
        let mut port = FixturePort {
            queries: vec![],
            replies: vec![
                Ok(ReadReply::Many(vec![None, Some(raw(3))])),
                Ok(ReadReply::Many(vec![Some(raw(4)), Some(raw(5))])),
                Err("fixture unavailable"),
            ]
            .into(),
        };
        assert_eq!(read_one(&mut port, chat(), 3), Ok(None));
        assert_eq!(read_one(&mut port, chat(), 4).unwrap().unwrap()["id"], 4);
        assert_eq!(read_one(&mut port, chat(), 5), Err("fixture unavailable"));
        assert_eq!(
            port.queries,
            vec![
                ReadQuery::Exact {
                    chat: chat(),
                    message_id: 3
                },
                ReadQuery::Exact {
                    chat: chat(),
                    message_id: 4
                },
                ReadQuery::Exact {
                    chat: chat(),
                    message_id: 5
                },
            ]
        );
    }
}
