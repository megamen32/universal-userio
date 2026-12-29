//! Typed source/author DTO decoding for the shared pure command envelope.
use serde_json::Value;

use crate::{command::keys, source_projection::{canonical_author, canonical_source, Author, Routing, Source}};

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn flag(value: &Value, key: &str) -> Option<bool> {
    value.get(key)?.as_bool()
}

fn routing(value: &Value) -> Option<Routing<'_>> {
    if !keys(value, &[
        "author_id", "author_name", "author_username", "author_first_name",
        "author_last_name", "reply_to_message_id", "reply_to_msg_id", "reply_to_top_id",
        "thread_id", "forum_topic", "is_exact_account_mention", "is_reply_to_account",
    ]) { return None; }
    Some(Routing {
        author_id: text(value,"author_id")?, author_name: text(value,"author_name")?,
        author_username: text(value,"author_username")?, author_first_name: text(value,"author_first_name")?,
        author_last_name: text(value,"author_last_name")?, reply_to_message_id: text(value,"reply_to_message_id")?,
        reply_to_msg_id: text(value,"reply_to_msg_id")?, reply_to_top_id: text(value,"reply_to_top_id")?,
        thread_id: text(value,"thread_id")?, forum_topic: flag(value,"forum_topic")?,
        is_exact_account_mention: flag(value,"is_exact_account_mention")?,
        is_reply_to_account: flag(value,"is_reply_to_account")?,
    })
}

pub(crate) fn author(input: &Value) -> Option<Value> {
    if !keys(input, &["author","routing"]) { return None; }
    let value = &input["author"];
    if !keys(value, &["channel","account_ref","conversation_kind","peer_id","direction",
                      "sender","sender_name","gmail_sender_id"]) { return None; }
    let a = Author {
        channel:text(value,"channel")?, account_ref:text(value,"account_ref")?,
        conversation_kind:text(value,"conversation_kind")?, peer_id:text(value,"peer_id")?,
        direction:text(value,"direction")?, sender:text(value,"sender")?,
        sender_name:text(value,"sender_name")?, gmail_sender_id:text(value,"gmail_sender_id")?,
    };
    Some(canonical_author(a, routing(&input["routing"])?))
}

pub(crate) fn source(input: &Value) -> Option<Value> {
    if !keys(input, &["source","routing"]) { return None; }
    let value = &input["source"];
    if !keys(value, &["account_ref","conversation_id","peer_id","conversation_kind","channel",
                      "message_id","provider_message_id","direction","thread_id","reply_to"]) { return None; }
    let s = Source {
        account_ref:text(value,"account_ref")?, conversation_id:text(value,"conversation_id")?,
        peer_id:text(value,"peer_id")?, conversation_kind:text(value,"conversation_kind")?,
        channel:text(value,"channel")?, message_id:text(value,"message_id")?,
        provider_message_id:text(value,"provider_message_id")?, direction:text(value,"direction")?,
        thread_id:text(value,"thread_id")?, reply_to:text(value,"reply_to")?,
    };
    Some(canonical_source(s, routing(&input["routing"])?))
}
