//! Private SDK read integration for the next Telegram and WhatsApp adapters.
//! The existing language-independent ChatPort read shapes are preserved.
//! The passed ports must already be bound by the caller; this is never an
//! account selector, credential source or public dispatcher. In particular,
//! WhatsApp SDK reads drain its bridge queue and are not stored-read routes.

use crate::telegram_sdk_read as telegram;
use crate::whatsapp_read_adapter as whatsapp;
use serde_json::Value;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SdkChatId {
    Text(String),
    Number(i64),
}

impl SdkChatId {
    fn whatsapp_ref(&self) -> whatsapp::ChatRef<'_> {
        match self {
            Self::Text(id) => whatsapp::ChatRef::Text(id),
            Self::Number(id) => whatsapp::ChatRef::Number(*id),
        }
    }

    fn into_telegram(self) -> telegram::ChatId {
        match self {
            Self::Text(id) => telegram::ChatId::Text(id),
            Self::Number(id) => telegram::ChatId::Number(id),
        }
    }
}

/// The three existing ChatPort read methods. A missing limit stays missing;
/// the concrete provider adapter owns its historical limit behavior.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SdkReadRequest {
    ListChats,
    Recent { chat: SdkChatId, limit: Option<i64> },
    Exact { chat: SdkChatId, message_id: i64 },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SdkReadResult {
    Chats(Vec<Value>),
    History(Vec<Value>),
    Message(Option<Value>),
}

impl SdkReadResult {
    /// Match the existing SDK invocation result: summary or message array,
    /// one message object, or no message. Not an HTTP or MCP envelope.
    pub(crate) fn into_sdk_value(self) -> Value {
        match self {
            Self::Chats(chats) => Value::Array(chats),
            Self::History(messages) => Value::Array(messages),
            Self::Message(message) => message.unwrap_or(Value::Null),
        }
    }
}

/// Run the existing typed queue-read implementation, not a stored-history
/// substitute. The caller supplies the concrete bound channel and resolver.
pub(crate) fn read_whatsapp<T, F>(
    channel: &mut whatsapp::ReadChannel<T, F>,
    request: SdkReadRequest,
) -> Result<SdkReadResult, whatsapp::ReadError<T::Error>>
where
    T: whatsapp::BridgeDrain,
    F: Fn(&str) -> Option<u64>,
{
    match request {
        SdkReadRequest::ListChats => Ok(SdkReadResult::Chats(
            channel
                .list_chats()?
                .iter()
                .map(whatsapp::ChatSummary::to_sdk_value)
                .collect(),
        )),
        SdkReadRequest::Recent { chat, limit } => Ok(SdkReadResult::History(
            channel
                .read_chat(chat.whatsapp_ref(), limit)?
                .iter()
                .map(whatsapp::ChatMessage::to_sdk_value)
                .collect(),
        )),
        SdkReadRequest::Exact { chat, message_id } => {
            let Ok(id) = u64::try_from(message_id) else {
                // SDK message IDs are signed Python integers. The legacy
                // WhatsApp read still drains once, then finds no negative
                // reference. Do not silently cast it or skip that effect.
                channel.poll()?;
                return Ok(SdkReadResult::Message(None));
            };
            Ok(SdkReadResult::Message(
                channel
                    .read_message(chat.whatsapp_ref(), id)?
                    .as_ref()
                    .map(whatsapp::ChatMessage::to_sdk_value),
            ))
        }
    }
}

/// The Telegram adapter already takes a bound message-read port. Dialog list
/// facts use the existing caller-selected dialog read; iterator-vs-batch
/// provider behavior and transport stay outside this projection.
pub(crate) trait TelegramSdkPort: telegram::ReadPort {
    fn list_dialog_facts(&mut self) -> Result<Vec<telegram::DialogFacts>, Self::Error>;
}

pub(crate) fn read_telegram<T: TelegramSdkPort>(
    port: &mut T,
    request: SdkReadRequest,
) -> Result<SdkReadResult, T::Error> {
    match request {
        SdkReadRequest::ListChats => Ok(SdkReadResult::Chats(
            port.list_dialog_facts()?
                .iter()
                .map(telegram::project_dialog)
                .collect(),
        )),
        SdkReadRequest::Recent { chat, limit } => Ok(SdkReadResult::History(
            telegram::read_recent(port, chat.into_telegram(), limit)?,
        )),
        SdkReadRequest::Exact { chat, message_id } => Ok(SdkReadResult::Message(
            telegram::read_one(port, chat.into_telegram(), message_id)?,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, collections::VecDeque, rc::Rc};

    struct WhatsappFixture {
        calls: Rc<Cell<usize>>,
        replies: VecDeque<Result<Value, &'static str>>,
    }

    impl whatsapp::BridgeDrain for WhatsappFixture {
        type Error = &'static str;
        fn drain_once(&mut self) -> Result<Value, Self::Error> {
            self.calls.set(self.calls.get() + 1);
            self.replies
                .pop_front()
                .expect("one bound drain per request")
        }
    }

    fn wa_fixture(
        replies: Vec<Result<Value, &'static str>>,
    ) -> (
        whatsapp::ReadChannel<WhatsappFixture, fn(&str) -> Option<u64>>,
        Rc<Cell<usize>>,
    ) {
        fn id(raw: &str) -> Option<u64> {
            (raw == "BRIDGE-1").then_some(223069749913779)
        }
        let calls = Rc::new(Cell::new(0));
        (
            whatsapp::ReadChannel::new(
                WhatsappFixture {
                    calls: calls.clone(),
                    replies: replies.into(),
                },
                id,
            ),
            calls,
        )
    }

    fn wa_message() -> Value {
        serde_json::json!({
            "key":{"id":"BRIDGE-1","remoteJid":"111@s.whatsapp.net","fromMe":false},
            "message":{"conversation":"fixture"}
        })
    }

    struct TelegramFixture {
        queries: Vec<telegram::ReadQuery>,
        replies: VecDeque<Result<telegram::ReadReply, &'static str>>,
        list_calls: usize,
        dialogs: Vec<telegram::DialogFacts>,
    }

    impl telegram::ReadPort for TelegramFixture {
        type Error = &'static str;
        fn fetch(
            &mut self,
            query: telegram::ReadQuery,
        ) -> Result<telegram::ReadReply, Self::Error> {
            self.queries.push(query);
            self.replies
                .pop_front()
                .expect("one bound read per request")
        }
    }

    impl TelegramSdkPort for TelegramFixture {
        fn list_dialog_facts(&mut self) -> Result<Vec<telegram::DialogFacts>, Self::Error> {
            self.list_calls += 1;
            Ok(self.dialogs.clone())
        }
    }

    fn tg_fixture(replies: Vec<Result<telegram::ReadReply, &'static str>>) -> TelegramFixture {
        TelegramFixture {
            queries: Vec::new(),
            replies: replies.into(),
            list_calls: 0,
            dialogs: vec![telegram::DialogFacts {
                id: telegram::ChatId::Number(111),
                dialog_title: Some("fixture".into()),
                entity_title: None,
                first_name: None,
                username: None,
                broadcast: false,
                megagroup: false,
                group: false,
                unread_count: 2,
            }],
        }
    }

    #[test]
    fn same_sdk_read_shape_through_actual_bound_adapter_paths() {
        let request = SdkReadRequest::Recent {
            chat: SdkChatId::Number(111),
            limit: Some(0),
        };
        let (mut wa, wa_calls) = wa_fixture(vec![Ok(serde_json::json!([wa_message()]))]);
        let mut tg = tg_fixture(vec![Ok(telegram::ReadReply::One(telegram::MessageFacts {
            id: 8,
            message: Some("fixture".into()),
            ..telegram::MessageFacts::default()
        }))]);
        let wa_value = read_whatsapp(&mut wa, request.clone())
            .unwrap()
            .into_sdk_value();
        let tg_value = read_telegram(&mut tg, request).unwrap().into_sdk_value();
        let wa_msg = &wa_value[0];
        let tg_msg = &tg_value[0];
        assert_eq!(
            wa_msg.as_object().unwrap().keys().collect::<Vec<_>>(),
            tg_msg.as_object().unwrap().keys().collect::<Vec<_>>()
        );
        assert_eq!(wa_msg["chat_id"], "111@s.whatsapp.net");
        assert_eq!(tg_msg["chat_id"], 111);
        assert_eq!(wa_msg["id"], 223069749913779u64);
        assert_eq!(tg_msg["id"], 8);
        assert_eq!(wa_msg["text"], "fixture");
        assert_eq!(tg_msg["text"], "fixture");
        assert_eq!(wa_calls.get(), 1);
        assert_eq!(
            tg.queries,
            vec![telegram::ReadQuery::Recent {
                chat: telegram::ChatId::Number(111),
                limit: Some(0)
            }]
        );
    }

    #[test]
    fn list_uses_only_existing_provider_specific_read_effect() {
        let (mut wa, calls) = wa_fixture(vec![Ok(serde_json::json!([wa_message()]))]);
        let mut tg = tg_fixture(vec![]);
        let wa_value = read_whatsapp(&mut wa, SdkReadRequest::ListChats)
            .unwrap()
            .into_sdk_value();
        let tg_value = read_telegram(&mut tg, SdkReadRequest::ListChats)
            .unwrap()
            .into_sdk_value();
        assert_eq!(
            wa_value[0].as_object().unwrap().keys().collect::<Vec<_>>(),
            tg_value[0].as_object().unwrap().keys().collect::<Vec<_>>()
        );
        assert_eq!(wa_value[0]["kind"], "dm");
        assert_eq!(tg_value[0]["kind"], "user");
        assert_eq!(tg_value[0]["unread_count"], 2);
        assert_eq!(calls.get(), 1);
        assert_eq!(tg.list_calls, 1);
        assert!(tg.queries.is_empty());
    }

    #[test]
    fn exact_negative_whatsapp_id_still_drains_but_never_coerces_to_unsigned() {
        let (mut wa, calls) = wa_fixture(vec![
            Ok(serde_json::json!([wa_message()])),
            Ok(serde_json::json!([])),
        ]);
        let chat = SdkChatId::Text("111@s.whatsapp.net".into());
        let absent = read_whatsapp(
            &mut wa,
            SdkReadRequest::Exact {
                chat: chat.clone(),
                message_id: -1,
            },
        )
        .unwrap();
        assert_eq!(absent.into_sdk_value(), Value::Null);
        let retained = read_whatsapp(
            &mut wa,
            SdkReadRequest::Exact {
                chat,
                message_id: 223069749913779,
            },
        )
        .unwrap();
        assert_eq!(retained.into_sdk_value()["text"], "fixture");
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn absent_and_failed_bound_reads_are_not_invented_or_retried() {
        let (mut wa, calls) = wa_fixture(vec![Err("wa fixture failed")]);
        let mut tg = tg_fixture(vec![
            Ok(telegram::ReadReply::Many(vec![
                None,
                Some(telegram::MessageFacts::default()),
            ])),
            Err("tg fixture failed"),
        ]);
        let request = SdkReadRequest::Exact {
            chat: SdkChatId::Number(111),
            message_id: 8,
        };
        assert_eq!(
            read_telegram(&mut tg, request.clone())
                .unwrap()
                .into_sdk_value(),
            Value::Null
        );
        assert_eq!(
            read_telegram(&mut tg, request.clone()),
            Err("tg fixture failed")
        );
        assert_eq!(
            read_whatsapp(&mut wa, request),
            Err(whatsapp::ReadError::Transport("wa fixture failed"))
        );
        assert_eq!(calls.get(), 1);
        assert_eq!(tg.queries.len(), 2);
    }
}
