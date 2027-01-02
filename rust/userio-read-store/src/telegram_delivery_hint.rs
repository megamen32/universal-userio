//! Existing local pagination hint for Telegram reconciliation, NEVER fresh
//! provider evidence, adoption, delivery proof, retry authority or ACK.
//! No route, provider read/send, claim, receipt mint, write or admission.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension};

#[derive(Debug)]
pub(crate) enum TelegramDeliveryHintError {
    MissingOrChangedScope,
    InvalidClockOrAnchor,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for TelegramDeliveryHintError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Exact existing admitted recovery request, already resolved canonical
/// conversation/account/peer and already observed current draft/body/generation
/// and window end. No successful production constructor in this candidate.
pub(crate) struct AdmittedTelegramDeliveryHint<'a> {
    owner: &'a AdmittedOwner<'a>,
    store: &'a ReadStore,
    draft: &'a str,
    conversation: &'a str,
    expected_body: &'a str,
    expected_generation: i64,
    account_ref: &'a str,
    peer_id: &'a str,
    after: f64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TelegramLocalHistoryHint {
    pub(crate) before_id: i64,
    pub(crate) competing_draft: bool,
}

fn anchor(
    message_id: Option<&str>,
    account_ref: &str,
    peer_id: &str,
) -> Result<i64, TelegramDeliveryHintError> {
    let prefix = format!("{account_ref}|{peer_id}:");
    let Some(suffix) = message_id.and_then(|id| id.strip_prefix(&prefix)) else {
        return Ok(0);
    };
    if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(0);
    }
    // CPython's normal integer conversion has a bounded digit count. Avoid
    // bigint allocation or overflowing. Leading zeroes are intentionally
    // allowed by this existing local hint, not by a provider evidence parser.
    if suffix.len() > 4300 {
        return Err(TelegramDeliveryHintError::InvalidClockOrAnchor);
    }
    let mut value = 0_i64;
    for digit in suffix.bytes() {
        value = value * 10 + i64::from(digit - b'0');
        if value > 2_147_483_646 {
            return Ok(0);
        }
    }
    Ok(value + 1)
}

impl ReadStore {
    /// Match SQLiteUserIOStore.telegram_delivery_history_context for the
    /// already bound current recovery request. Recheck exact scope/generation
    /// before both local reads in a single SQLite snapshot. The first message
    /// by legacy order is the only candidate; a different prefix does not
    /// permit searching for a more favorable later hint.
    pub(crate) fn telegram_delivery_history_hint(
        &self,
        fact: &AdmittedTelegramDeliveryHint<'_>,
    ) -> Result<TelegramLocalHistoryHint, TelegramDeliveryHintError> {
        if !std::ptr::eq(self, fact.store)
            || fact.draft.is_empty()
            || fact.conversation.is_empty()
            || fact.expected_generation < 0
            || fact.account_ref.is_empty()
            || fact.peer_id.is_empty()
        {
            return Err(TelegramDeliveryHintError::MissingOrChangedScope);
        }
        if !fact.after.is_finite() {
            return Err(TelegramDeliveryHintError::InvalidClockOrAnchor);
        }
        let tx = self.connection.unchecked_transaction()?;
        let owner = fact.owner.user_id();
        let scoped = tx
            .query_row(
                include_str!("telegram_delivery_hint_scope.sql"),
                params![
                    owner,
                    fact.draft,
                    fact.conversation,
                    fact.expected_body,
                    fact.expected_generation,
                    fact.account_ref,
                    fact.peer_id
                ],
                |_| Ok(()),
            )
            .optional()?;
        if scoped.is_none() {
            return Err(TelegramDeliveryHintError::MissingOrChangedScope);
        }
        let competing = tx
            .query_row(
                include_str!("telegram_delivery_hint_competing.sql"),
                params![owner, fact.conversation, fact.expected_body, fact.draft],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        let message_id: Option<String> = tx
            .query_row(
                include_str!("telegram_delivery_hint_anchor.sql"),
                params![owner, fact.conversation, fact.after],
                |r| r.get(0),
            )
            .optional()?;
        let before_id = anchor(message_id.as_deref(), fact.account_ref, fact.peer_id)?;
        tx.commit()?;
        Ok(TelegramLocalHistoryHint {
            before_id,
            competing_draft: competing,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn fixture() -> ReadStore {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/telegram_delivery_hint.sql"))
            .unwrap();
        connection.execute_batch("PRAGMA query_only=ON").unwrap();
        ReadStore { connection }
    }

    #[test]
    fn exact_owner_cutoff_first_anchor_and_competing_draft() {
        let store = fixture();
        for (owner, body, generation, after, before_id, competing_draft) in [
            ("owner-a", "fictional text", 4, 9.0, 11, true),
            ("owner-a", "fictional text", 4, 10.0, 0, true),
            ("owner-a", "fictional text", 4, 12.0, 14, true),
            ("owner-a", "fictional text", 4, 13.0, 2147483647, true),
            ("owner-a", "fictional text", 4, 14.0, 0, true),
            ("owner-a", "fictional text", 4, 15.0, 1, true),
            ("owner-a", "fictional text", 4, 16.0, 0, true),
            ("owner-a", "fictional text", 4, 99.0, 0, true),
            ("owner-b", "foreign fictional", 9, 9.0, 81, false),
        ] {
            let owner = AdmittedOwner::from_admission(owner).unwrap();
            let fact = AdmittedTelegramDeliveryHint {
                owner: &owner,
                store: &store,
                draft: "draft",
                conversation: "chat",
                expected_body: body,
                expected_generation: generation,
                account_ref: "fixture-account",
                peer_id: "fixture-peer",
                after,
            };
            assert_eq!(
                store.telegram_delivery_history_hint(&fact).unwrap(),
                TelegramLocalHistoryHint {
                    before_id,
                    competing_draft
                }
            );
        }
    }

    #[test]
    fn changed_scope_and_invalid_clock_fail_before_any_hint() {
        let store = fixture();
        let other = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let mut fact = AdmittedTelegramDeliveryHint {
            owner: &owner,
            store: &other,
            draft: "draft",
            conversation: "chat",
            expected_body: "fictional text",
            expected_generation: 4,
            account_ref: "fixture-account",
            peer_id: "fixture-peer",
            after: 9.0,
        };
        assert!(matches!(
            store.telegram_delivery_history_hint(&fact),
            Err(TelegramDeliveryHintError::MissingOrChangedScope)
        ));
        fact.store = &store;
        fact.expected_generation = 5;
        assert!(matches!(
            store.telegram_delivery_history_hint(&fact),
            Err(TelegramDeliveryHintError::MissingOrChangedScope)
        ));
        fact.expected_generation = 4;
        fact.account_ref = "wrong-account";
        assert!(matches!(
            store.telegram_delivery_history_hint(&fact),
            Err(TelegramDeliveryHintError::MissingOrChangedScope)
        ));
        fact.account_ref = "fixture-account";
        fact.after = f64::INFINITY;
        assert!(matches!(
            store.telegram_delivery_history_hint(&fact),
            Err(TelegramDeliveryHintError::InvalidClockOrAnchor)
        ));
        assert!(matches!(
            anchor(Some(&format!("a|b:{}", "0".repeat(4301))), "a", "b"),
            Err(TelegramDeliveryHintError::InvalidClockOrAnchor)
        ));
    }
}
