//! Complete pure display JSON projection of an admitted Python search._hit row.
//! SQL selection, owner scope, attachment/routing extraction, HTML-to-text,
//! score rounding and provider-link classification stay at trusted boundaries.
//! No request dispatch, credential/provider access, navigation or grant.
use crate::{
    search_presentation::project_search_presentation,
    search_provider_link::prepare_provider_link,
    source_projection::{canonical_author, source_view, Author, Routing, Source},
};
use serde_json::{json, Value};

/// Existing normalized row strings and display facts. Not deserialized from a
/// request, and not an admission proof. The caller must supply one already-
/// authorized row, its own routing metadata and the existing display adapters.
pub(crate) struct PreparedSearchHit<'a> {
    pub(crate) source: &'a str,
    pub(crate) account_ref: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) peer_id: &'a str,
    pub(crate) conversation_kind: &'a str,
    pub(crate) direction: &'a str,
    pub(crate) sender: &'a str,
    pub(crate) sender_name: &'a str,
    pub(crate) display_name: &'a str,
    pub(crate) received_at: f64,
    pub(crate) provider_thread_id: &'a str,
    pub(crate) provider_reply_to: &'a str,
    pub(crate) routing: Routing<'a>,
    pub(crate) already_rendered_snippet: &'a str,
    pub(crate) match_type: &'a str,
    /// Existing round(float(score), 6) result; do not introduce a new ranking.
    pub(crate) rounded_score: f64,
    /// Existing trusted configured base, display text only.
    pub(crate) trusted_base_url: &'a str,
    /// Existing public provider-link classifier result, never a URL to visit.
    pub(crate) prepared_provider_link: &'a str,
    pub(crate) peer_username: &'a str,
}

fn provider_id<'a>(account_ref: &str, message_id: &'a str) -> &'a str {
    if account_ref.is_empty() {
        return "";
    }
    message_id.strip_prefix(account_ref)
        .and_then(|tail| tail.strip_prefix('|'))
        .map_or("", |tail| tail.rsplit_once(':').map_or(tail, |(_, id)| id))
}

fn safe_prepared_display_link(source: &str, username: &str, link: &str) -> bool {
    // Match the exact existing classifier instead of Rust's broader inherent
    // Unicode alphanumeric property. Empty prepared links remain permitted.
    // These are display strings only, never navigation or authority.
    link.is_empty() || link == prepare_provider_link(Some(source), Some(username))
}

/// Project one full public search result without supplying access or performing
/// any read. The fields exactly match the existing Python _hit output; invalid
/// prepared numeric/link values fail closed rather than silently changing type.
pub(crate) fn project_search_hit(row: PreparedSearchHit<'_>) -> Result<Value, &'static str> {
    if !row.received_at.is_finite()
        || !row.rounded_score.is_finite()
        || !safe_prepared_display_link(row.source, row.peer_username, row.prepared_provider_link)
    {
        return Err("invalid_search_presentation");
    }
    let display = project_search_presentation(
        row.source, row.conversation_id, row.message_id, row.already_rendered_snippet,
        row.trusted_base_url,
    );
    let direction = if row.direction.is_empty() { "incoming" } else { row.direction };
    let author = canonical_author(Author {
        channel: &display.channel, account_ref: row.account_ref,
        conversation_kind: row.conversation_kind, peer_id: row.peer_id,
        direction, sender: row.sender, sender_name: row.sender_name,
        // Existing search._hit does not supply gmail_sender_id.
        gmail_sender_id: "",
    }, row.routing);
    let coordinates = source_view(Source {
        account_ref: row.account_ref, conversation_id: row.conversation_id,
        peer_id: row.peer_id, conversation_kind: row.conversation_kind,
        channel: &display.channel, message_id: row.message_id,
        provider_message_id: provider_id(row.account_ref, row.message_id),
        direction, thread_id: row.provider_thread_id, reply_to: row.provider_reply_to,
    }, row.routing);
    Ok(json!({
        "conversation_id": row.conversation_id, "message_id": row.message_id,
        "source": row.source, "channel": display.channel.as_str(), "account_ref": row.account_ref,
        "peer_id": row.peer_id, "sender": row.sender, "display_name": row.display_name,
        "received_at": row.received_at, "direction": direction, "author": author,
        "provider_message_id": coordinates.source.provider_message_id,
        "thread_id": coordinates.thread_id,
        "reply_to_provider_message_id": coordinates.reply_to_provider_message_id,
        "snippet": display.snippet.as_str(), "match_type": row.match_type,
        "score": row.rounded_score, "deep_link": display.deep_link.as_str(),
        "provider_link": row.prepared_provider_link,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text<'a>(value: &'a Value, key: &str) -> &'a str {
        value[key].as_str().unwrap()
    }
    fn routing(value: &Value) -> Routing<'_> {
        let optional = |key| value.get(key).and_then(Value::as_str).unwrap_or("");
        let flag = |key| value.get(key).and_then(Value::as_bool).unwrap_or(false);
        Routing {
            author_id: optional("author_id"), author_name: optional("author_name"),
            author_username: optional("author_username"),
            author_first_name: optional("author_first_name"), author_last_name: optional("author_last_name"),
            reply_to_message_id: optional("reply_to_message_id"), reply_to_msg_id: optional("reply_to_msg_id"),
            reply_to_top_id: optional("reply_to_top_id"), thread_id: optional("thread_id"),
            forum_topic: flag("forum_topic"), is_exact_account_mention: flag("is_exact_account_mention"),
            is_reply_to_account: flag("is_reply_to_account"),
        }
    }

    fn prepared(case: &Value) -> PreparedSearchHit<'_> {
        let row = &case["row"];
        PreparedSearchHit {
            source: text(row, "source"), account_ref: text(row, "account_ref"),
            conversation_id: text(row, "conversation_id"), message_id: text(row, "message_id"),
            peer_id: text(row, "peer_id"), conversation_kind: text(row, "conversation_kind"),
            direction: text(row, "direction"), sender: text(row, "sender"),
            sender_name: text(row, "sender_name"), display_name: text(row, "display_name"),
            received_at: row["received_at"].as_f64().unwrap(),
            provider_thread_id: text(row, "provider_thread_id"),
            provider_reply_to: text(row, "provider_reply_to"),
            routing: routing(&case["prepared_routing"]),
            already_rendered_snippet: text(case, "rendered_snippet"),
            match_type: text(case, "match_type"), rounded_score: case["rounded_score"].as_f64().unwrap(),
            trusted_base_url: text(case, "base_url"),
            prepared_provider_link: text(case, "prepared_provider_link"),
            peer_username: text(row, "peer_username"),
        }
    }

    #[test]
    fn exact_existing_python_search_hit_full_json() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/search_hit_projection.json"
        )).unwrap();
        for case in cases.as_array().unwrap() {
            assert_eq!(project_search_hit(prepared(case)).unwrap(), case["expected"], "{}", case["name"]);
        }
    }

    #[test]
    fn prepared_link_guard_uses_exact_python_unicode_category() {
        assert!(safe_prepared_display_link("telegram", "@name_2", "https://t.me/name_2"));
        assert!(safe_prepared_display_link("telegram", "𑼄", "https://t.me/𑼄"));
        assert!(!safe_prepared_display_link("telegram", "a\u{0345}", "https://t.me/a\u{0345}"));
        assert!(!safe_prepared_display_link("telegram", "name", "https://t.me/other"));
        assert!(safe_prepared_display_link("telegram", "name", ""));
    }

    #[test]
    fn malformed_prepared_display_values_do_not_emit_partial_json() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/search_hit_projection.json"
        )).unwrap();
        let mut row = prepared(&cases[0]);
        row.rounded_score = f64::NAN;
        assert!(project_search_hit(row).is_err());
        let mut row = prepared(&cases[0]);
        row.prepared_provider_link = "https://fixture.invalid/unrelated";
        assert!(project_search_hit(row).is_err());
        let mut row = prepared(&cases[0]);
        row.prepared_provider_link = "https://t.me/other_fixture";
        assert!(project_search_hit(row).is_err());
    }
}
