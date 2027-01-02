//! Source-only WhatsApp SDK read adapter, derived from channels/whatsapp.py.
//! The existing bridge queue drain consumes its local queue even when called
//! by a read. This module only defines the typed boundary for that effect;
//! it does not construct an HTTP client, access a session or send anything.
//! The separate stored WhatsApp connector continues to use the common stored
//! connector contract; its registered capabilities are not changed here.

use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectionError {
    MalformedDrain,
    MalformedMessage,
    UnsupportedProviderValue,
    StableReferenceUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReadError<E> {
    Transport(E),
    Projection(ProjectionError),
}

/// An already-bound caller supplies the existing queue-drain port. No
/// address, account, credential, retry, acknowledgement or write operation
/// can be constructed by a read-channel method.
pub trait BridgeDrain {
    type Error;
    fn drain_once(&mut self) -> Result<Value, Self::Error>;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ChatRef<'a> {
    Text(&'a str),
    Number(i64),
}

fn normalize_chat_id(chat: ChatRef<'_>) -> String {
    let value = match chat {
        ChatRef::Text(value) => value.to_owned(),
        ChatRef::Number(value) => value.to_string(),
    };
    if value.contains('@') {
        value
    } else {
        format!("{}@s.whatsapp.net", value.trim_start_matches('+'))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ChatMessage {
    pub(crate) chat_id: String,
    pub(crate) id: u64,
    pub(crate) text: String,
    pub(crate) sender_id: String,
    pub(crate) out: bool,
}

impl ChatMessage {
    /// The SDK DTO contains no provider ID, timestamp, media, reply or
    /// button evidence for this legacy adapter path. Preserve the defaults.
    pub(crate) fn to_sdk_value(&self) -> Value {
        json!({
            "chat_id": self.chat_id, "id": self.id, "text": self.text,
            "sender_id": self.sender_id, "date": null, "media_type": null,
            "filename": null, "caption": null, "buttons": [], "out": self.out,
            "reply_to_msg_id": null, "provider_message_id": null,
            "provider_reply_to_message_id": null,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ChatSummary {
    pub(crate) id: String,
}

impl ChatSummary {
    pub(crate) fn to_sdk_value(&self) -> Value {
        json!({
            "id": self.id, "title": self.id, "username": null,
            "kind": "dm", "unread_count": 0,
        })
    }
}

/// First observed chat order, omitting empty IDs, as in the local SDK inbox.
/// No drain, lookup, provider or content access is performed here.
pub(crate) fn project_chat_summaries<'a>(
    ids: impl IntoIterator<Item = &'a str>,
) -> Vec<ChatSummary> {
    let mut seen = BTreeSet::new();
    ids.into_iter()
        .filter(|id| !id.is_empty() && seen.insert(*id))
        .map(|id| ChatSummary { id: id.to_owned() })
        .collect()
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|number| number != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

/// Supported ordinary bridge text and ID values. Baileys text fields and IDs
/// are strings. The legacy scalar coercion for boolean/integer values is
/// retained; arbitrary container repr and nonintegral numeric formatting are
/// outside this typed boundary rather than inventing a different text.
fn scalar_text(value: Option<&Value>) -> Result<String, ProjectionError> {
    let Some(value) = value.filter(|value| truthy(value)) else {
        return Ok(String::new());
    };
    match value {
        Value::String(value) => Ok(value.clone()),
        Value::Bool(value) => Ok(if *value { "True" } else { "False" }.to_owned()),
        Value::Number(value) if value.is_i64() || value.is_u64() => Ok(value.to_string()),
        _ => Err(ProjectionError::UnsupportedProviderValue),
    }
}

fn extract_text(item: &Value) -> Result<String, ProjectionError> {
    let Some(message) = item.get("message").filter(|message| message.is_object()) else {
        return Ok(String::new());
    };
    if let Some(text) = message.get("conversation").filter(|value| truthy(value)) {
        return scalar_text(Some(text));
    }
    if let Some(text) = message
        .get("extendedTextMessage")
        .and_then(|part| part.get("text"))
        .filter(|value| truthy(value))
    {
        return scalar_text(Some(text));
    }
    for kind in ["imageMessage", "videoMessage", "documentMessage"] {
        if let Some(text) = message
            .get(kind)
            .and_then(|part| part.get("caption"))
            .filter(|value| truthy(value))
        {
            return scalar_text(Some(text));
        }
    }
    Ok(String::new())
}

/// The injected pure reference resolver must implement the existing shared
/// SDK stable_ref_id contract. This lane neither changes the hash nor guesses
/// a reference when that resolver has not yet been ported.
pub(crate) fn project_message<F>(item: &Value, stable_ref_id: &F) -> Result<ChatMessage, ProjectionError>
where
    F: Fn(&str) -> Option<u64>,
{
    if !item.is_object() {
        return Err(ProjectionError::MalformedMessage);
    }
    let key = item.get("key").filter(|value| truthy(value));
    if key.is_some_and(|value| !value.is_object()) {
        return Err(ProjectionError::MalformedMessage);
    }
    let bridge_id = scalar_text(key.and_then(|key| key.get("id")))?;
    let chat_id = scalar_text(key.and_then(|key| key.get("remoteJid")))?;
    let id = stable_ref_id(&bridge_id)
        .filter(|id| *id <= 0xFFFF_FFFF_FFFF)
        .ok_or(ProjectionError::StableReferenceUnavailable)?;
    let text = extract_text(item)?;
    let out = key.and_then(|key| key.get("fromMe")).is_some_and(truthy);
    Ok(ChatMessage {
        sender_id: chat_id.clone(),
        chat_id,
        id,
        text,
        out,
    })
}


fn project_captured_batch<F>(response: &Value, stable_ref_id: &F)
    -> Result<Vec<ChatMessage>, ProjectionError>
where
    F: Fn(&str) -> Option<u64>,
{
    let rows = if !truthy(response) {
        &[][..]
    } else {
        response.as_array().ok_or(ProjectionError::MalformedDrain)?
    };
    rows.iter().map(|row| project_message(row, stable_ref_id)).collect()
}

fn select_history(inbox: &[ChatMessage], chat: &str, limit: Option<i64>) -> Vec<ChatMessage> {
    let mut matching: Vec<_> = inbox
        .iter()
        .filter(|message| message.chat_id == chat)
        .cloned()
        .collect();
    // Python matches[: limit or 100] preserves arrival order, with
    // None/zero taking 100, negative limits dropping that many from tail.
    let limit = limit.filter(|limit| *limit != 0).unwrap_or(100);
    let count = if limit < 0 {
        matching.len().saturating_sub(usize::try_from(limit.unsigned_abs()).unwrap_or(usize::MAX))
    } else {
        usize::try_from(limit).unwrap_or(usize::MAX)
    };
    matching.truncate(count);
    matching
}

/// Recent history from previously captured JSON rows only. The caller owns
/// the complete admitted inbox evidence and supplies the existing SDK
/// reference resolver. This operation never drains a queue or accesses a
/// provider, store or account.
pub fn project_captured_whatsapp_history<F>(
    captured: &Value, chat: &str, limit: Option<i64>, stable_ref_id: &F,
) -> Result<Vec<Value>, ProjectionError>
where
    F: Fn(&str) -> Option<u64>,
{
    let inbox = project_captured_batch(captured, stable_ref_id)?;
    let chat = normalize_chat_id(ChatRef::Text(chat));
    Ok(select_history(&inbox, &chat, limit).iter().map(ChatMessage::to_sdk_value).collect())
}

/// Chat summaries from the complete, already admitted captured inbox only.
/// Preserve first observed chat order and omit empty identifiers; no drain.
pub fn project_captured_whatsapp_chats<F>(
    captured: &Value,
    stable_ref_id: &F,
) -> Result<Vec<Value>, ProjectionError>
where
    F: Fn(&str) -> Option<u64>,
{
    let inbox = project_captured_batch(captured, stable_ref_id)?;
    Ok(
        project_chat_summaries(inbox.iter().map(|message| message.chat_id.as_str()))
            .iter()
            .map(ChatSummary::to_sdk_value)
            .collect(),
    )
}

fn select_message<'a>(inbox: &'a [ChatMessage], chat: &str, id: u64) -> Option<&'a ChatMessage> {
    inbox
        .iter()
        .find(|message| message.chat_id == chat && message.id == id)
}

/// Exact first matching chat/display ID from a complete, already selected
/// immutable snapshot. The display ID never grants a different chat's row.
/// All rows are validated before selection, as in the legacy inbox projection.
pub fn project_captured_whatsapp_message<F>(
    captured: &Value,
    chat: &str,
    id: u64,
    stable_ref_id: &F,
) -> Result<Option<Value>, ProjectionError>
where
    F: Fn(&str) -> Option<u64>,
{
    let inbox = project_captured_batch(captured, stable_ref_id)?;
    let chat = normalize_chat_id(ChatRef::Text(chat));
    Ok(select_message(&inbox, &chat, id).map(ChatMessage::to_sdk_value))
}

pub struct ReadChannel<T, F> {
    transport: T,
    stable_ref_id: F,
    inbox: Vec<ChatMessage>,
}

impl<T, F> ReadChannel<T, F>
where
    T: BridgeDrain,
    F: Fn(&str) -> Option<u64>,
{
    pub fn new(transport: T, stable_ref_id: F) -> Self {
        Self {
            transport,
            stable_ref_id,
            inbox: Vec::new(),
        }
    }

    /// The single existing drain effect remains supplied by the caller.
    /// A failed transport/row projection is an error, never a successful
    /// empty read. As in the SDK, the inbox is extended only after the
    /// complete batch has been projected.
    pub(crate) fn poll(&mut self) -> Result<Vec<ChatMessage>, ReadError<T::Error>> {
        let response = self.transport.drain_once().map_err(ReadError::Transport)?;
        let incoming = project_captured_batch(&response, &self.stable_ref_id)
            .map_err(ReadError::Projection)?;
        self.inbox.extend(incoming.iter().cloned());
        Ok(incoming)
    }

    pub(crate) fn list_chats(&mut self) -> Result<Vec<ChatSummary>, ReadError<T::Error>> {
        self.poll()?;
        Ok(project_chat_summaries(
            self.inbox.iter().map(|message| message.chat_id.as_str()),
        ))
    }

    pub(crate) fn read_chat(
        &mut self,
        chat: ChatRef<'_>,
        limit: Option<i64>,
    ) -> Result<Vec<ChatMessage>, ReadError<T::Error>> {
        let chat = normalize_chat_id(chat);
        self.poll()?;
        Ok(select_history(&self.inbox, &chat, limit))
    }

    pub(crate) fn read_message(
        &mut self,
        chat: ChatRef<'_>,
        id: u64,
    ) -> Result<Option<ChatMessage>, ReadError<T::Error>> {
        let chat = normalize_chat_id(chat);
        self.poll()?;
        Ok(select_message(&self.inbox, &chat, id).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::VecDeque;

    struct MockDrain {
        batches: VecDeque<Result<Value, &'static str>>,
        calls: usize,
    }

    impl BridgeDrain for MockDrain {
        type Error = &'static str;
        fn drain_once(&mut self) -> Result<Value, Self::Error> {
            self.calls += 1;
            self.batches.pop_front().expect("expected one mock drain")
        }
    }

    fn fixture_id(id: &str) -> Option<u64> {
        // Exact synthetic stable_ref_id values from the existing Python SDK.
        Some(match id {
            "BRIDGE-1" => 223069749913779,
            "BRIDGE-2" => 90802451317173,
            "BRIDGE-3" => 159158204512488,
            "BRIDGE-4" => 167409315664542,
            "" => 250348346448124,
            _ => return None,
        })
    }

    fn channel(
        batches: Vec<Result<Value, &'static str>>,
    ) -> ReadChannel<MockDrain, fn(&str) -> Option<u64>> {
        ReadChannel::new(
            MockDrain {
                batches: batches.into(),
                calls: 0,
            },
            fixture_id,
        )
    }

    fn item(id: &str, chat: &str, out: bool, message: Value) -> Value {
        json!({"key":{"id":id,"remoteJid":chat,"fromMe":out},"message":message})
    }

    const A: &str = "111@s.whatsapp.net";
    const B: &str = "222@lid";

    #[test]
    fn text_precedence_and_exact_dto_fields() {
        let cases = [
            (
                json!({"conversation":"first","extendedTextMessage":{"text":"second"},"imageMessage":{"caption":"third"}}),
                "first",
            ),
            (
                json!({"conversation":"","extendedTextMessage":{"text":"привет"},"imageMessage":{"caption":"third"}}),
                "привет",
            ),
            (
                json!({"imageMessage":{"caption":""},"videoMessage":{"caption":"video"},"documentMessage":{"caption":"document"}}),
                "video",
            ),
            (json!({"documentMessage":{"caption":"doc"}}), "doc"),
            (json!({"unsupported":{"caption":"not exposed"}}), ""),
            (json!(42), ""),
        ];
        for (message, text) in cases {
            let actual =
                project_message(&item("BRIDGE-1", A, false, message), &fixture_id).unwrap();
            assert_eq!(
                actual.to_sdk_value(),
                json!({
                    "chat_id":A,"id":223069749913779u64,"text":text,"sender_id":A,"date":null,
                    "media_type":null,"filename":null,"caption":null,"buttons":[],"out":false,
                    "reply_to_msg_id":null,"provider_message_id":null,"provider_reply_to_message_id":null
                })
            );
        }
        let missing = project_message(&json!({}), &fixture_id).unwrap();
        assert_eq!(missing.id, 250348346448124);
        assert_eq!(missing.chat_id, "");
        assert_eq!(missing.sender_id, "");
        assert_eq!(missing.text, "");
        assert!(!missing.out);
    }

    #[test]
    fn actual_read_sequence_drains_once_and_preserves_arrival_order() {
        let mut channel = channel(vec![
            Ok(json!([
                item("BRIDGE-1", A, false, json!({"conversation":"old"})),
                item("BRIDGE-2", B, true, json!({"conversation":"other"})),
                item("BRIDGE-3", A, true, json!({"conversation":"new"}))
            ])),
            Ok(json!([])),
            Ok(json!([])),
            Ok(json!([])),
        ]);
        let list = channel.list_chats().unwrap();
        assert_eq!(
            list.iter()
                .map(ChatSummary::to_sdk_value)
                .collect::<Vec<_>>(),
            vec![
                json!({"id":A,"title":A,"username":null,"kind":"dm","unread_count":0}),
                json!({"id":B,"title":B,"username":null,"kind":"dm","unread_count":0}),
            ]
        );
        let first = channel.read_chat(ChatRef::Text("+++111"), Some(1)).unwrap();
        assert_eq!(
            first
                .iter()
                .map(|message| message.text.as_str())
                .collect::<Vec<_>>(),
            vec!["old"]
        );
        let all = channel.read_chat(ChatRef::Number(111), Some(0)).unwrap();
        assert_eq!(
            all.iter()
                .map(|message| message.text.as_str())
                .collect::<Vec<_>>(),
            vec!["old", "new"]
        );
        assert!(all[1].out);
        let wrong_chat = channel
            .read_message(ChatRef::Text(B), fixture_id("BRIDGE-1").unwrap())
            .unwrap();
        assert!(wrong_chat.is_none());
        assert_eq!(channel.transport.calls, 4);
    }

    #[test]
    fn legacy_negative_limit_and_message_lookup_first_match() {
        let batch = json!([
            item("BRIDGE-1", A, false, json!({"conversation":"first"})),
            item("BRIDGE-1", A, false, json!({"conversation":"duplicate"})),
            item("BRIDGE-3", A, false, json!({"conversation":"last"}))
        ]);
        let mut channel = channel(vec![Ok(batch), Ok(json!([])), Ok(json!([]))]);
        let result = channel.read_chat(ChatRef::Text(A), Some(-1)).unwrap();
        assert_eq!(
            result
                .iter()
                .map(|message| message.text.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "duplicate"]
        );
        let result = channel.read_chat(ChatRef::Text(A), Some(i64::MIN)).unwrap();
        assert!(result.is_empty());
        let single = channel
            .read_message(ChatRef::Text(A), fixture_id("BRIDGE-1").unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(single.text, "first");
        assert_eq!(channel.transport.calls, 3);
    }

    #[test]
    fn failed_drains_are_not_retried_or_converted_to_empty_history() {
        let mut channel = channel(vec![
            Ok(json!([item(
                "BRIDGE-1",
                A,
                false,
                json!({"conversation":"retained"})
            )])),
            Err("transport stopped"),
            Ok(json!([
                item("BRIDGE-2", A, false, json!({"conversation":"discarded"})),
                json!({"key":"malformed"})
            ])),
            Ok(json!([])),
        ]);
        assert_eq!(channel.read_chat(ChatRef::Text(A), None).unwrap().len(), 1);
        assert_eq!(
            channel.read_chat(ChatRef::Text(A), None),
            Err(ReadError::Transport("transport stopped"))
        );
        assert_eq!(
            channel.read_chat(ChatRef::Text(A), None),
            Err(ReadError::Projection(ProjectionError::MalformedMessage))
        );
        let retained = channel.read_chat(ChatRef::Text(A), None).unwrap();
        assert_eq!(
            retained
                .iter()
                .map(|message| message.text.as_str())
                .collect::<Vec<_>>(),
            vec!["retained"]
        );
        assert_eq!(channel.transport.calls, 4);
    }

    #[test]
    fn no_new_identity_or_unsupported_provider_coercion() {
        assert_eq!(
            project_message(&item("unknown", A, false, json!({})), &fixture_id),
            Err(ProjectionError::StableReferenceUnavailable)
        );
        assert_eq!(
            project_message(
                &item(
                    "BRIDGE-1",
                    A,
                    false,
                    json!({"conversation":{"unexpected":"shape"}})
                ),
                &fixture_id
            ),
            Err(ProjectionError::UnsupportedProviderValue)
        );
        let malformed = json!({"not":"a queue"});
        let mut channel = channel(vec![Ok(malformed), Ok(json!(null))]);
        assert_eq!(
            channel.list_chats(),
            Err(ReadError::Projection(ProjectionError::MalformedDrain))
        );
        assert_eq!(channel.list_chats().unwrap(), vec![]);
        assert_eq!(channel.transport.calls, 2);
    }
}
