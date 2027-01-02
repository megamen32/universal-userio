//! Dormant exact-only hybrid text leg from the already retained, verified
//! same runtime and semantic request. No conversion into text admission,
//! no fuzzy/attachment fallback, no result or raw identity exposure outside
//! this private composition. The caller must do this before provider work.
use super::{BoundConfiguredSemanticMessage, NativeReadReply, PrivateCombinedReadRuntime};
use crate::{
    search_exact_composition::ExactTextPageWithRank,
    search_exact_page::ExactTextScope,
    search_request_params::{first_stripped_search_query, SearchMatchType, SemanticMessageMode},
    AdmittedOwner,
};

/// Opaque exact text leg from one successful ordinary same-owner read page.
/// The selected IDs are for legacy candidate suppression only, not current
/// semantic row authorization or final public result.
pub(in super::super) struct BoundHybridExactSelection<'proof, 'store, 'request> {
    runtime: &'proof PrivateCombinedReadRuntime,
    bound: &'proof BoundConfiguredSemanticMessage<'store, 'request>,
    page: ExactTextPageWithRank<'proof>,
}

impl<'store, 'request> BoundConfiguredSemanticMessage<'store, 'request> {
    pub(in super::super) fn select_private_hybrid_exact_rowids<'proof>(
        &'proof self,
        runtime: &'proof PrivateCombinedReadRuntime,
    ) -> Result<BoundHybridExactSelection<'proof, 'store, 'request>, NativeReadReply> {
        self.select_private_hybrid_exact_rowids_inner(runtime, None)
    }

    fn select_private_hybrid_exact_rowids_inner<'proof>(
        &'proof self,
        runtime: &'proof PrivateCombinedReadRuntime,
        snapshot: Option<&rusqlite::Transaction<'_>>,
    ) -> Result<BoundHybridExactSelection<'proof, 'store, 'request>, NativeReadReply> {
        let (verified, params) = match snapshot {
            Some(snapshot) => self.rechecked_snapshot_verified_owner(runtime, snapshot)?,
            None => self.rechecked_metadata_inputs(runtime)?,
        };
        // Exact-only subset. Legacy always executes exact first, but the
        // current fuzzy batch/scorer is not a completed final-page producer.
        // Never omit required fuzzy or attachment arms to claim hybrid parity.
        if params.mode != SemanticMessageMode::Hybrid
            || params.match_type != SearchMatchType::Exact
            || !params.has_query_terms
            || self.observed.capabilities.download
        {
            return Err(super::refused(503, "search unavailable"));
        }
        let (retained, _) = runtime.retained_pair();
        let store = retained.service().store();
        let facts = verified
            .current_identity(store)
            .map_err(|_| super::unavailable())?;
        let owner =
            AdmittedOwner::from_admission(facts.user_id()).ok_or_else(super::unavailable)?;
        let pairs = self.observed.parsed.query_pairs();
        let query = first_stripped_search_query(&pairs);
        let ids: Vec<_> = params.conversation_ids.iter().map(String::as_str).collect();
        let scope = ExactTextScope {
            source: params.source.as_deref(),
            account_ref: params.account_ref.as_deref(),
            conversation_ids: (!ids.is_empty()).then_some(ids.as_slice()),
        };
        // Same fixed legacy HTTP presentation base, never request supplied.
        // The ordinary query path is shared and preserves one read snapshot.
        let page = match snapshot {
            Some(snapshot) => store.exact_search_text_page_with_rank_in_snapshot(
                &owner,
                scope,
                query,
                i64::from(params.limit),
                params.offset,
                "https://msg.bezrabotnyi.com",
                snapshot,
            ),
            None => store.exact_search_text_page_with_rank(
                &owner,
                scope,
                query,
                i64::from(params.limit),
                params.offset,
                "https://msg.bezrabotnyi.com",
            ),
        }
        .map_err(|_| super::refused(503, "search unavailable"))?;
        match snapshot {
            Some(snapshot) => {
                self.rechecked_snapshot_metadata_inputs(runtime, snapshot)?;
            }
            None => runtime.recheck_private_retained_semantic_message(self)?,
        }
        Ok(BoundHybridExactSelection {
            runtime,
            bound: self,
            page,
        })
    }

    /// Actual coverage-only fallback caller has already checked the same
    /// retained snapshot and selected no provider operation. Execute the
    /// existing exact page once, then revalidate only its selected locators
    /// in this very snapshot, with current policy and no refill.
    pub(in super::super) fn project_private_hybrid_fallback_in_snapshot(
        &self,
        runtime: &PrivateCombinedReadRuntime,
        snapshot: &rusqlite::Transaction<'_>,
        owner: &AdmittedOwner<'_>,
    ) -> Result<Vec<serde_json::Value>, NativeReadReply> {
        let selected = self.select_private_hybrid_exact_rowids_inner(runtime, Some(snapshot))?;
        selected.project_rechecked_current_exact_hits(runtime, self, snapshot, owner)
    }
}

impl BoundHybridExactSelection<'_, '_, '_> {
    /// Revalidate only this already-selected exact page within the same
    /// final retained snapshot used for semantic rows. No new index query,
    /// caller-supplied scope/terms or refill; policy uses actual current
    /// owner/read capability proven in this transaction.
    pub(in super::super) fn project_rechecked_current_exact_hits(
        &self,
        runtime: &PrivateCombinedReadRuntime,
        bound: &BoundConfiguredSemanticMessage<'_, '_>,
        snapshot: &rusqlite::Transaction<'_>,
        owner: &AdmittedOwner<'_>,
    ) -> Result<Vec<serde_json::Value>, NativeReadReply> {
        if !std::ptr::eq(self.runtime, runtime) || !std::ptr::eq(self.bound, bound) {
            return Err(super::forbidden());
        }
        let (identity, params) = bound.rechecked_snapshot_metadata_inputs(runtime, snapshot)?;
        if identity.user_id() != owner.user_id()
            || params.mode != SemanticMessageMode::Hybrid
            || params.match_type != SearchMatchType::Exact
        {
            return Err(super::forbidden());
        }
        self.page
            .project_rechecked_selected_in_snapshot(
                owner,
                snapshot,
                crate::workspace_chat_policy::ReadCapabilityFact::Enabled,
            )
            .map_err(|_| super::refused(503, "search unavailable"))
    }

    /// Only same actual retained proof may supply this ordered suppression
    /// list. Its presence does not authorize or certify a semantic result.
    pub(in super::super) fn rechecked_rowids_for(
        &self,
        runtime: &PrivateCombinedReadRuntime,
        bound: &BoundConfiguredSemanticMessage<'_, '_>,
    ) -> Result<&[i64], NativeReadReply> {
        if !std::ptr::eq(self.runtime, runtime) || !std::ptr::eq(self.bound, bound) {
            return Err(super::forbidden());
        }
        runtime.recheck_private_retained_semantic_message(bound)?;
        Ok(self.page.selected_rowids())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::super::tests::{configured_metadata::configured_fixture, Fixture};
    use super::*;
    use crate::{
        auth_startup_config::fictional_auth_startup,
        read_process_startup::{combined_selection::fictional_pair, select_startup},
    };
    use rusqlite::Connection;
    use std::{fs, path::Path};

    const HEADERS: [(&str, &str); 1] = [("authorization", "Bearer fictional-hybrid")];
    const ROUTE: &str = "/v1/search?q=alpha%20beta&scope=message&mode=hybrid&match_type=exact&source=telegram&conversation_ids=chat&user_id=fictional-other-owner";

    fn retained(path: &Path) -> PrivateCombinedReadRuntime {
        let read = select_startup(|name| match name {
            "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
            "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
            _ => panic!("unexpected fictional selector"),
        })
        .unwrap();
        fictional_pair(
            read,
            fictional_auth_startup("fictional-hybrid", "").unwrap(),
        )
        .unwrap()
        .open_combined_read_runtime()
        .unwrap()
    }

    fn fixture_rows(path: &Path) {
        let db = Connection::open(path).unwrap();
        db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read';
        UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:download';
        CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT,conversation_id TEXT,kind TEXT,message_rowid INTEGER UNIQUE,text TEXT);
        CREATE VIRTUAL TABLE search_fts USING fts5(text, tokenize='trigram');
        CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
        ('fictional-configured-owner','chat','fictional-key','fictional-route','telegram','Fictional group',1,'telegram:a','42','group'),
        ('fictional-other-owner','chat','fictional-key','fictional-route','telegram','Foreign fictional group',1,'telegram:a','42','group');
        INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,sender,received_at) VALUES
        (10,'fictional-configured-owner','telegram','telegram:a|42:1','chat','Alpha beta','Fictional author',10),
        (11,'fictional-other-owner','telegram','telegram:a|42:1','chat','Alpha beta','Foreign fictional author',99);
        INSERT INTO search_documents VALUES
        (101,'fictional-configured-owner','chat','message',10,'alpha beta fictional author'),
        (102,'fictional-other-owner','chat','message',11,'alpha beta foreign fictional author');
        INSERT INTO search_fts(rowid,text) SELECT id,text FROM search_documents;").unwrap();
    }

    #[test]
    fn retained_exact_display_rechecks_same_snapshot_and_refuses_changed_bound() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "hybrid-current-exact.sqlite");
        fixture_rows(&path);
        let runtime = retained(&path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let selection = bound.select_private_hybrid_exact_rowids(&runtime).unwrap();
        let (handle, _) = runtime.retained_pair();
        let store = handle.service().store();
        let snapshot = store.connection.unchecked_transaction().unwrap();
        let (identity, _) = bound
            .rechecked_snapshot_metadata_inputs(&runtime, &snapshot)
            .unwrap();
        let owner = AdmittedOwner::from_admission(identity.user_id()).unwrap();
        let hits = selection
            .project_rechecked_current_exact_hits(&runtime, &bound, &snapshot, &owner)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["message_id"], "telegram:a|42:1");
        assert_eq!(hits[0]["match_type"], "exact");
        assert!(hits[0]["analysis_policy"].is_object());
        snapshot.rollback().unwrap();
        let another = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let snapshot = store.connection.unchecked_transaction().unwrap();
        assert!(selection
            .project_rechecked_current_exact_hits(&runtime, &another, &snapshot, &owner)
            .is_err());
        snapshot.rollback().unwrap();
        // Fictional edit after original exact selection; no second index
        // query or replacement, and the original suppression IDs stay put.
        let db = Connection::open(&path).unwrap();
        db.execute(
            "UPDATE messages SET body='changed unrelated' WHERE rowid=10",
            [],
        )
        .unwrap();
        let snapshot = store.connection.unchecked_transaction().unwrap();
        assert!(selection
            .project_rechecked_current_exact_hits(&runtime, &bound, &snapshot, &owner)
            .unwrap()
            .is_empty());
        snapshot.rollback().unwrap();
        assert_eq!(
            selection.rechecked_rowids_for(&runtime, &bound).unwrap(),
            &[10]
        );
    }

    #[test]
    fn exact_rank_ids_only_same_retained_proof_foreign_runtime_and_missing_fuzzy_refuse() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "hybrid-selected-ids.sqlite");
        fixture_rows(&path);
        let before = fs::read(&path).unwrap();
        let runtime = retained(&path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let selection = bound.select_private_hybrid_exact_rowids(&runtime).unwrap();
        assert_eq!(
            selection.rechecked_rowids_for(&runtime, &bound).unwrap(),
            &[10]
        );
        let another = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        assert!(selection.rechecked_rowids_for(&runtime, &another).is_err());
        let foreign_runtime = retained(&path);
        assert!(selection
            .rechecked_rowids_for(&foreign_runtime, &bound)
            .is_err());
        let all_route = ROUTE.replace("match_type=exact", "match_type=all");
        let all = runtime
            .verify_private_retained_semantic_message("GET", &all_route, &HEADERS)
            .unwrap();
        assert!(all.select_private_hybrid_exact_rowids(&runtime).is_err());
        let semantic_route = ROUTE.replace("mode=hybrid", "mode=semantic");
        let semantic = runtime
            .verify_private_retained_semantic_message("GET", &semantic_route, &HEADERS)
            .unwrap();
        assert!(semantic
            .select_private_hybrid_exact_rowids(&runtime)
            .is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}
