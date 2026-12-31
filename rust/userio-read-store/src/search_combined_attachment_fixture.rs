//! Fixture-only proof and legacy projection, never compiled into runtime.
//! There is no production live extraction source or evidence constructor.
//! These tests own an in-memory SQLite fixture, freeze it query-only, then
//! select independent fictional extracted text from that same snapshot.
//! No caller-supplied extracted text, bool assertion, files or downloads.
use super::*;
use crate::{
    search_exact_page::ExactTextScope, search_routing::SearchRoutingLocator,
    verified_read_admission::VerifiedCapabilityMask, AdmittedOwner,
};
use rusqlite::Connection;
use userio_core::{
    search_hit_composition::{prepare_and_project_search_hit, SearchHitRow},
    source_projection::Routing,
};

const MAX_OBSERVATIONS: usize = 64;
const MAX_EXTRACT_BYTES: i64 = 128000;

enum FixtureMode {
    Current,
    Stale,
    Missing,
}

#[derive(Debug, PartialEq, Eq)]
enum FixtureRefusal {
    NotAuthorized,
    Unavailable,
    NoCurrentExtraction,
}

struct OwnedFixtureStore {
    store: ReadStore,
}

impl OwnedFixtureStore {
    fn new(mode: FixtureMode) -> Self {
        let connection = Connection::open_in_memory().unwrap();
        for schema in [
            include_str!("../tests/fixtures/search_exact_composition.sql"),
            include_str!("../tests/fixtures/search_combined_final.sql"),
            include_str!("../tests/fixtures/search_attachment_live_proof.sql"),
        ] {
            connection.execute_batch(schema).unwrap();
        }
        match mode {
            FixtureMode::Current => (),
            FixtureMode::Stale => {
                connection
                    .execute_batch(
                        "UPDATE fixture_live_attachment_text SET extracted_text='alpha gamma'
                    WHERE user_id='fixture-owner' AND message_id='telegram:a|42:2' AND idx=0;",
                    )
                    .unwrap();
            }
            FixtureMode::Missing => {
                connection
                    .execute_batch(
                        "DELETE FROM fixture_live_attachment_text
                    WHERE user_id='fixture-owner' AND message_id='telegram:a|42:2' AND idx=0;",
                    )
                    .unwrap();
            }
        }
        connection.execute_batch("PRAGMA query_only=ON;").unwrap();
        Self {
            store: ReadStore { connection },
        }
    }

    fn pending<'s, 'f, 'a, 'r>(
        &'s self,
        fact: &'f VerifiedAttachmentRead<'a, 'r>,
    ) -> ScopedCombinedExactCandidate<'s, 'f, 'a, 'r> {
        self.store
            .project_private_combined_exact_page(fact)
            .unwrap()
            .into_iter()
            .find_map(|row| match row {
                CombinedProjectionRow::AttachmentEvidenceRequired(candidate)
                    if candidate.locator().document_id == 102 =>
                {
                    Some(candidate)
                }
                _ => None,
            })
            .expect("fixture index-only hit must remain pending in production plan")
    }

    /// The original page's pending candidate is only a locator, not evidence.
    /// Reselect that exact identity and page under the same immutable fact in
    /// the fresh owned read transaction, then read the current message and
    /// independently prepared fixture extraction. All checks precede any hit.
    fn verify_and_project(
        &self,
        fact: &VerifiedAttachmentRead<'_, '_>,
        pending: &ScopedCombinedExactCandidate<'_, '_, '_, '_>,
    ) -> Result<Value, FixtureRefusal> {
        use FixtureRefusal::*;
        if !fact.capabilities.read
            || !fact.capabilities.download
            || !std::ptr::eq(&self.store, pending.store)
            || !std::ptr::eq(fact, pending.fact)
        {
            return Err(NotAuthorized);
        }
        let query_only: bool = self
            .store
            .connection
            .query_row("PRAGMA query_only", [], |r| r.get(0))
            .map_err(|_| Unavailable)?;
        if !query_only {
            return Err(Unavailable);
        }
        let snapshot = self
            .store
            .connection
            .unchecked_transaction()
            .map_err(|_| Unavailable)?;
        let normalized = normalize_search_text(fact.query);
        let terms = prepare_normalized_query(&normalized)
            .map_err(|_| Unavailable)?
            .ok_or(Unavailable)?;
        if terms.requires_unindexed() {
            return Err(Unavailable);
        }
        let current_page = self
            .store
            .indexed_exact_combined_page(fact)
            .map_err(|_| Unavailable)?;
        let current = current_page
            .iter()
            .find(|c| c.locator() == pending.locator())
            .ok_or(Unavailable)?;
        let c = current.locator();
        let loc = SearchFinalLocator {
            document_id: c.document_id,
            message_rowid: c.message_rowid,
            source: &c.source,
            account_ref: &c.account_ref,
            conversation_id: &c.conversation_id,
            message_id: &c.message_id,
        };
        let scope = SearchFinalScope {
            source: fact.scope.source,
            account_ref: fact.scope.account_ref,
            conversation_ids: fact.scope.conversation_ids,
        };
        let mut rows = self
            .store
            .search_final_rows(fact.owner, scope, &[loc])
            .map_err(|_| Unavailable)?;
        if rows.len() != 1 {
            return Err(Unavailable);
        }
        let row = rows.pop().ok_or(Unavailable)?;
        if row.admitted_owner != fact.owner.user_id()
            || row.document_id != c.document_id
            || row.message_rowid != c.message_rowid
            || row.source != c.source
            || row.account_ref != c.account_ref
            || row.conversation_id != c.conversation_id
            || row.message_id != c.message_id
            || row.received_at != c.received_at
            || !row.body_present
            || row.message_sender.is_none()
        {
            return Err(Unavailable);
        }
        let received_at = row
            .received_at
            .filter(|v| v.is_finite())
            .ok_or(Unavailable)?;
        // This is the pending ATTACHMENT-only case, not an already body-proved
        // hit. If its body changed into a match, repeat the ordinary page.
        let body_input =
            crate::search_exact_revalidation::exact_live_normalizer_input(fact.owner, &row)
                .map_err(|_| Unavailable)?;
        let body_normalized = normalize_search_text(&body_input);
        if terms
            .tokens
            .iter()
            .all(|token| body_normalized.contains(*token))
        {
            return Err(Unavailable);
        }
        let (index_ids, _) = self
            .store
            .current_attachment_index_evidence(&snapshot, fact, &terms, &[current])
            .map_err(|_| Unavailable)?;
        if !index_ids.contains(&c.document_id) {
            return Err(NoCurrentExtraction);
        }
        let mut stmt = self
            .store
            .connection
            .prepare(include_str!(
                "../tests/fixtures/search_attachment_live_proof_select.sql"
            ))
            .map_err(|_| Unavailable)?;
        let extracted = stmt
            .query_map(
                params![
                    fact.owner.user_id(),
                    c.document_id,
                    c.message_rowid,
                    c.source,
                    c.account_ref,
                    c.conversation_id,
                    c.message_id,
                    c.received_at,
                    MAX_EXTRACT_BYTES,
                    (MAX_OBSERVATIONS + 1) as i64
                ],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .map_err(|_| Unavailable)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| Unavailable)?;
        drop(stmt);
        if extracted.len() > MAX_OBSERVATIONS
            || extracted
                .iter()
                .any(|(raw, indexed)| raw.is_none() || indexed.is_none())
        {
            return Err(Unavailable);
        }
        let matched = extracted.iter().any(|(raw, indexed)| {
            let Some(raw) = raw else {
                return false;
            };
            let Some(indexed) = indexed else {
                return false;
            };
            let text = normalize_search_text(raw);
            &text == indexed && terms.tokens.iter().all(|token| text.contains(*token))
        });
        if !matched {
            return Err(NoCurrentExtraction);
        }
        drop(extracted);
        // Actual attachment evidence here comes ONLY from the synthetic read
        // above. Apply the same existing message-body hit projection, not the
        // extraction text; legacy _hit clips/render its body to 300 chars.
        let key = SearchRoutingLocator {
            source: &row.source,
            message_id: &row.message_id,
        };
        let mut metadata = self
            .store
            .search_routing_batch(fact.owner, &[key])
            .map_err(|_| Unavailable)?;
        if metadata.len() != 1 {
            return Err(Unavailable);
        }
        let metadata = metadata.pop().ok_or(Unavailable)?;
        let routing = Routing {
            author_id: &metadata.author_id,
            author_name: &metadata.author_name,
            author_username: &metadata.author_username,
            author_first_name: &metadata.author_first_name,
            author_last_name: &metadata.author_last_name,
            reply_to_message_id: &metadata.reply_to_message_id,
            reply_to_msg_id: &metadata.reply_to_msg_id,
            reply_to_top_id: &metadata.reply_to_top_id,
            thread_id: &metadata.thread_id,
            forum_topic: metadata.forum_topic,
            is_exact_account_mention: metadata.is_exact_account_mention,
            is_reply_to_account: metadata.is_reply_to_account,
        };
        let hit = prepare_and_project_search_hit(SearchHitRow {
            source: &row.source,
            account_ref: &row.account_ref,
            conversation_id: &row.conversation_id,
            message_id: &row.message_id,
            peer_id: &row.peer_id,
            conversation_kind: &row.conversation_kind,
            direction: &row.direction,
            sender: &row.sender,
            sender_name: &row.sender_name,
            display_name: &row.display_name,
            received_at,
            provider_thread_id: &row.provider_thread_id,
            provider_reply_to: &row.provider_reply_to,
            routing,
            body: &row.body,
            match_type: "exact",
            score: 1.0,
            trusted_base_url: PUBLIC_WEB_URL,
            peer_username: &row.peer_username,
        })
        .map_err(|_| Unavailable)?;
        snapshot.commit().map_err(|_| Unavailable)?;
        Ok(hit)
    }
}

fn fact<'a>(
    owner: &'a AdmittedOwner<'a>,
    read: bool,
    download: bool,
) -> VerifiedAttachmentRead<'a, 'static> {
    VerifiedAttachmentRead {
        owner,
        capabilities: VerifiedCapabilityMask {
            read,
            send: false,
            download,
        },
        scope: ExactTextScope {
            source: Some("telegram"),
            account_ref: None,
            conversation_ids: None,
        },
        query: "alpha beta",
        limit: 200,
        offset: 0,
    }
}

#[test]
fn owned_fixture_live_attachment_proof_projects_exact_legacy_message_body() {
    let owned = OwnedFixtureStore::new(FixtureMode::Current);
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let admitted = fact(&owner, true, true);
    let pending = owned.pending(&admitted);
    let hit = owned.verify_and_project(&admitted, &pending).unwrap();
    let expected: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/search_attachment_live_proof.json"
    ))
    .unwrap();
    assert_eq!(hit, expected);
    let snippet = hit["snippet"].as_str().unwrap();
    assert_eq!(snippet.chars().count(), 300);
    assert!(!snippet.contains("beta") && !snippet.contains("ＡＬＰＨＡ"));
}

#[test]
fn stale_or_missing_extraction_never_turns_the_index_hit_into_fixture_proof() {
    for mode in [FixtureMode::Stale, FixtureMode::Missing] {
        let owned = OwnedFixtureStore::new(mode);
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let admitted = fact(&owner, true, true);
        let pending = owned.pending(&admitted);
        assert!(matches!(
            owned.verify_and_project(&admitted, &pending),
            Err(FixtureRefusal::NoCurrentExtraction)
        ));
    }
}

#[test]
fn equal_but_distinct_fact_other_store_and_disabled_caps_are_refused() {
    let owned = OwnedFixtureStore::new(FixtureMode::Current);
    let other = OwnedFixtureStore::new(FixtureMode::Current);
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let admitted = fact(&owner, true, true);
    let equal_but_distinct = fact(&owner, true, true);
    let pending = owned.pending(&admitted);
    assert!(matches!(
        owned.verify_and_project(&equal_but_distinct, &pending),
        Err(FixtureRefusal::NotAuthorized)
    ));
    assert!(matches!(
        other.verify_and_project(&admitted, &pending),
        Err(FixtureRefusal::NotAuthorized)
    ));
    for (read, download) in [(false, true), (true, false), (false, false)] {
        let restricted = fact(&owner, read, download);
        assert!(matches!(
            owned.verify_and_project(&restricted, &pending),
            Err(FixtureRefusal::NotAuthorized)
        ));
    }
}
