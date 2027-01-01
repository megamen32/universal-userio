//! Pure bounded ordinary Telegram provider-page poll decoding.
//! The caller supplies the complete ordered canonical message evidence and
//! its local successful-response time. This module cannot establish either;
//! it does not fetch, admit, acknowledge, persist or activate any operation.

use super::{timestamp, PollObservation, PollObservationScope};
use crate::{live_history_header::valid_provider_page, live_history_identity_plan::scoped_row_ids};
use serde_json::{json, Value};
use std::collections::BTreeSet;

impl<'a> PollObservation<'a> {
    /// Decode all current poll aggregates or reject the whole page. Expected
    /// row identities must come from the already admitted account and the
    /// canonical message resolver, not from the untrusted provider response.
    /// The caller still owns provider request admission, successful response
    /// correlation, current permission/account rechecks and atomic storage.
    /// No observation is emitted for a row without a poll.
    pub fn decode_provider_page(
        expected_rows: &[PollObservationScope<'a>],
        page: &'a Value,
        received_at: &'a Value,
        limit: u64,
    ) -> Result<Vec<Self>, &'static str> {
        const INVALID: &str = "invalid_provider_history";
        if !(1..=100).contains(&limit) || !valid_provider_page(page, limit) {
            return Err(INVALID);
        }
        // Never derive local receipt time from the provider page or one row.
        timestamp(received_at)?;
        let rows = page["messages"].as_array().ok_or(INVALID)?;
        if rows.len() != expected_rows.len() {
            return Err(INVALID);
        }
        let Some(first) = expected_rows.first() else {
            return Ok(vec![]);
        };
        if first.user_id.is_empty() || first.channel != "telegram" {
            return Err("invalid_poll_scope");
        }
        let scope = json!({
            "account_ref":first.account_ref,"conversation_id":first.conversation_id,
            "peer_id":first.peer_id,"channel":first.channel
        });
        let mut local = BTreeSet::new();
        let mut native = BTreeSet::new();
        let mut observations = Vec::new();
        for (expected, item) in expected_rows.iter().zip(rows) {
            if (
                expected.user_id,
                expected.account_ref,
                expected.conversation_id,
                expected.peer_id,
                expected.channel,
            ) != (
                first.user_id,
                first.account_ref,
                first.conversation_id,
                first.peer_id,
                first.channel,
            ) {
                return Err("invalid_poll_scope");
            }
            // Validate every row, including those without an aggregate, so
            // malformed or cross-scope entries cannot be silently skipped.
            let (message_id, provider_message_id) = scoped_row_ids(&scope, item).ok_or(INVALID)?;
            if message_id != expected.message_id
                || provider_message_id != expected.provider_message_id
                || !local.insert(message_id)
                || !native.insert(provider_message_id)
            {
                return Err(INVALID);
            }
            if let Some(observation) = Self::parse(*expected, item, received_at)? {
                observations.push(observation);
            }
        }
        Ok(observations)
    }
}
