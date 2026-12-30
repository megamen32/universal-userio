//! Internal pure search display composition after the existing admitted-row
//! boundary. No SQL, authority, transport, provider effects or URL navigation.
//! Normalized stored fields/routing lexemes are supplied by the existing trusted
//! caller; their presence is not an admission proof.
use crate::{
    search_hit_projection::{project_search_hit, PreparedSearchHit},
    search_html_lexer::prepare_native_search_snippet,
    search_presentation::channel,
    search_provider_link::prepare_provider_link,
    search_score::prepare_search_score,
    source_projection::Routing,
};
use serde_json::Value;

pub(crate) struct SearchHitRow<'a> {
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
    pub(crate) body: &'a str,
    pub(crate) match_type: &'a str,
    pub(crate) score: f64,
    pub(crate) trusted_base_url: &'a str,
    pub(crate) peer_username: &'a str,
}

/// Display-only projection. Refuse unsupported HTML instead of showing the
/// raw markup or trying another implementation; non-finite numeric values
/// likewise cannot produce partial public JSON.
pub(crate) fn prepare_and_project_search_hit(row: SearchHitRow<'_>) -> Result<Value, &'static str> {
    let snippet = prepare_native_search_snippet(channel(row.source), row.body)
        .map_err(|_| "unsupported_search_html")?;
    let score = prepare_search_score(row.score)?;
    // The existing provider link classifier uses raw source, not its channel.
    let link = prepare_provider_link(Some(row.source), Some(row.peer_username));
    project_search_hit(PreparedSearchHit {
        source: row.source,
        account_ref: row.account_ref,
        conversation_id: row.conversation_id,
        message_id: row.message_id,
        peer_id: row.peer_id,
        conversation_kind: row.conversation_kind,
        direction: row.direction,
        sender: row.sender,
        sender_name: row.sender_name,
        display_name: row.display_name,
        received_at: row.received_at,
        provider_thread_id: row.provider_thread_id,
        provider_reply_to: row.provider_reply_to,
        routing: row.routing,
        already_rendered_snippet: &snippet,
        match_type: row.match_type,
        rounded_score: score,
        trusted_base_url: row.trusted_base_url,
        prepared_provider_link: &link,
        peer_username: row.peer_username,
    })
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
            author_id: optional("author_id"),
            author_name: optional("author_name"),
            author_username: optional("author_username"),
            author_first_name: optional("author_first_name"),
            author_last_name: optional("author_last_name"),
            reply_to_message_id: optional("reply_to_message_id"),
            reply_to_msg_id: optional("reply_to_msg_id"),
            reply_to_top_id: optional("reply_to_top_id"),
            thread_id: optional("thread_id"),
            forum_topic: flag("forum_topic"),
            is_exact_account_mention: flag("is_exact_account_mention"),
            is_reply_to_account: flag("is_reply_to_account"),
        }
    }
    fn row(case: &Value) -> SearchHitRow<'_> {
        let row = &case["row"];
        SearchHitRow {
            source: text(row, "source"),
            account_ref: text(row, "account_ref"),
            conversation_id: text(row, "conversation_id"),
            message_id: text(row, "message_id"),
            peer_id: text(row, "peer_id"),
            conversation_kind: text(row, "conversation_kind"),
            direction: text(row, "direction"),
            sender: text(row, "sender"),
            sender_name: text(row, "sender_name"),
            display_name: text(row, "display_name"),
            received_at: row["received_at"].as_f64().unwrap(),
            provider_thread_id: text(row, "provider_thread_id"),
            provider_reply_to: text(row, "provider_reply_to"),
            routing: routing(&case["prepared_routing"]),
            body: text(row, "body"),
            match_type: text(case, "match_type"),
            score: case["raw_score"].as_f64().unwrap(),
            trusted_base_url: text(case, "base_url"),
            peer_username: text(row, "peer_username"),
        }
    }
    #[test]
    fn exact_existing_and_composed_python_golden_cases() {
        for fixture in [
            include_str!("../tests/fixtures/search_hit_projection.json"),
            include_str!("../tests/fixtures/search_hit_composition.json"),
        ] {
            let cases: Value = serde_json::from_str(fixture).unwrap();
            for case in cases.as_array().unwrap() {
                assert_eq!(
                    prepare_and_project_search_hit(row(case)).unwrap(),
                    case["expected"],
                    "{}",
                    case["name"]
                );
            }
        }
    }
    #[test]
    fn no_partial_projection_for_unsupported_html_or_numbers() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/search_hit_composition.json"
        ))
        .unwrap();
        let mut input = row(&cases[0]);
        input.body = "<div>&unsupported_entity;</div>";
        assert_eq!(
            prepare_and_project_search_hit(input),
            Err("unsupported_search_html")
        );
        let mut input = row(&cases[0]);
        input.score = f64::NAN;
        assert_eq!(
            prepare_and_project_search_hit(input),
            Err("invalid_search_presentation")
        );
        let mut input = row(&cases[0]);
        input.received_at = f64::INFINITY;
        assert_eq!(
            prepare_and_project_search_hit(input),
            Err("invalid_search_presentation")
        );
    }
}
