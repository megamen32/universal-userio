//! Actual configured diagnostic coverage for an empty or disabled semantic
//! request. Same retained owner and fixed namespace, independent of opt-in;
//! no provider, semantic hit, unproved namespace, or fuzzy/attachment fallback.
use super::super::super::super::{
    effective_identity, read_saved_fields, semantic_namespace_observation::observe_snapshot,
    unavailable, ConfiguredCoverageIdentity, PrivateCombinedReadRuntime,
};
use super::super::super::{saved_enabled, truthy};
use super::*;
use crate::{
    read_process_startup::trusted_composition::{
        configured_search_admission::configured_semantic_admission::BoundConfiguredSemanticMessage,
        NativeReadReply,
    },
    search_request_params::{SearchMatchType, SemanticMessageMode},
};
use serde_json::json;

#[derive(Eq, PartialEq)]
struct FallbackConfiguration {
    identity: ConfiguredCoverageIdentity,
    enabled: bool,
    origin: ObservedOrigin,
}

fn observe_fallback_configuration(
    store: &ReadStore,
    verified: &VerifiedConfiguredOwner<'_>,
    snapshot: &Transaction<'_>,
    defaults: &SelectedSemanticQueryDefaults,
    empty: bool,
) -> Result<Option<FallbackConfiguration>, NativeReadReply> {
    let saved = read_saved_fields(store, verified)?;
    let Some(identity) = effective_identity(&saved, &defaults.identity)? else {
        return Ok(None);
    };
    let owner = verified
        .current_identity(store)
        .map_err(|_| unavailable())?;
    let enabled = truthy(
        saved_enabled(store, owner.user_id())
            .map_err(|_| unavailable())?
            .as_deref()
            .unwrap_or(&defaults.enabled),
    );
    if !empty && enabled {
        // Actual provider-capable branch remains in the normal orchestrator.
        return Ok(None);
    }
    let origin =
        observe_snapshot(snapshot, owner.user_id(), &identity).map_err(|_| unavailable())?;
    Ok(Some(FallbackConfiguration {
        identity,
        enabled,
        origin,
    }))
}

impl PrivateCombinedReadRuntime {
    pub(in crate::read_process_startup::trusted_composition::configured_search_admission) fn try_private_configured_semantic_fallback(
        &self,
        bound: &BoundConfiguredSemanticMessage<'_, '_>,
    ) -> Result<Option<NativeReadReply>, NativeReadReply> {
        self.try_configured_fallback_with_selector(
            bound,
            || select_semantic_defaults(|name| std::env::var_os(name)).map_err(|_| unavailable()),
            Instant::now,
        )
    }

    fn try_configured_fallback_with_selector(
        &self,
        bound: &BoundConfiguredSemanticMessage<'_, '_>,
        mut select: impl FnMut() -> Result<SelectedSemanticQueryDefaults, NativeReadReply>,
        clock: impl FnMut() -> Instant,
    ) -> Result<Option<NativeReadReply>, NativeReadReply> {
        let (_, parameters) = bound.rechecked_metadata_inputs(self)?;
        let empty = !parameters.has_query_terms;
        if !empty && parameters.match_type != SearchMatchType::Exact {
            return Ok(None);
        }
        let (runtime, _) = self.retained_pair();
        let store = runtime.service().store();
        let snapshot = store
            .connection
            .unchecked_transaction()
            .map_err(|_| unavailable())?;
        let (verified, params) = bound.rechecked_snapshot_coverage_owner(self, &snapshot)?;
        let Some(current) =
            observe_fallback_configuration(store, verified, &snapshot, &select()?, empty)?
        else {
            snapshot.rollback().map_err(|_| unavailable())?;
            return Ok(None);
        };
        let identity = verified
            .current_identity(store)
            .map_err(|_| unavailable())?;
        let owner = AdmittedOwner::from_admission(identity.user_id()).ok_or_else(unavailable)?;
        let scope: Vec<_> = params.conversation_ids.iter().map(String::as_str).collect();
        let fingerprint = &current.identity.fingerprint;
        let mut cache = runtime
            .search_text_coverage_cache
            .try_borrow_mut()
            .map_err(|_| unavailable())?;
        // Shared fixed text/global/scope cache acquisition; no COUNT on
        // valid hits and no invented data completeness or namespace.
        let mut pending = observe_configured_pending(
            &mut cache,
            store,
            verified,
            &snapshot,
            fingerprint,
            current.origin,
            &scope,
            clock,
        )
        .map_err(|_| unavailable())?;
        let text = TextCoverageFacts {
            owner: identity.user_id(),
            fingerprint: Some(fingerprint),
            messages: pending.text.counts.messages,
            conversations: pending.text.counts.conversations,
            age: pending.text.age,
        };
        let global = semantic_facts(
            identity.user_id(),
            fingerprint,
            (pending.global.counts, pending.global.age),
            &[],
        );
        let scoped = pending
            .scoped
            .as_ref()
            .map(|p| semantic_facts(identity.user_id(), fingerprint, (p.counts, p.age), &scope));
        let coverage = project_search_coverage(
            &owner,
            CoverageConfiguration::Configured { fingerprint },
            &scope,
            Some(&text),
            Some(&global),
            scoped.as_ref(),
        )
        .map_err(|_| unavailable())?;
        let results = if !empty && params.mode == SemanticMessageMode::Hybrid {
            bound.project_private_hybrid_fallback_in_snapshot(self, &snapshot, &owner)?
        } else {
            Vec::new()
        };
        let (after_owner, after_params) =
            bound.rechecked_snapshot_coverage_owner(self, &snapshot)?;
        if after_params != params
            || observe_fallback_configuration(store, after_owner, &snapshot, &select()?, empty)?
                .as_ref()
                != Some(&current)
        {
            return Err(unavailable());
        }
        snapshot.rollback().map_err(|_| unavailable())?;
        self.recheck_private_retained_semantic_message(bound)?;
        pending.publish(&mut cache);

        let (semantic, mode_used) = if empty {
            (json!({"available":false}), "none")
        } else {
            (json!({"available":false,"reason":"not_configured"}), "text")
        };
        Ok(Some(NativeReadReply {
            status: 200,
            body: json!({
                "results":results, "scope":"message", "coverage":coverage,
                "semantic":semantic, "mode_used":mode_used,
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::super::super::super::super::tests::{
        configured_metadata::configured_fixture, Fixture,
    };
    use super::super::super::super::tests::{retained, HEADERS, OWNER};
    use super::*;
    use rusqlite::Connection;
    use std::{path::Path, time::Duration};

    fn defaults(enabled: bool) -> SelectedSemanticQueryDefaults {
        select_semantic_defaults(|name| match name {
            "USERIO_SEARCH_QDRANT_URL" => Some("fixture-q".into()),
            "USERIO_SEARCH_QDRANT_COLLECTION" => Some("fictional-cache-collection".into()),
            "USERIO_SEARCH_EMBEDDING_URL" => Some("fixture-e".into()),
            "USERIO_SEARCH_EMBEDDING_MODEL" => Some("fixture-m".into()),
            "USERIO_SEARCH_SEMANTIC_ENABLED" => Some(if enabled { "YES" } else { "NO" }.into()),
            _ => None,
        })
        .unwrap()
    }
    fn seed(path: &Path) {
        // The existing successful-path count fixture uses the identical
        // retained owner, namespace, scope and synthetic data tables.
        super::super::tests::seed(path, &defaults(true));
    }
    #[test]
    fn disabled_and_empty_return_real_configured_scoped_coverage_no_effect() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "configured-fallback.sqlite");
        seed(&path);
        let runtime = retained(&path);
        let at = Instant::now();
        for (route, enabled, mode, semantic) in [
            ("/v1/search?q=fixture&scope=message&mode=semantic&match_type=exact&conversation_ids=a,a",
             false,"text",json!({"available":false,"reason":"not_configured"})),
            ("/v1/search?q=&scope=message&mode=hybrid&match_type=exact&conversation_ids=a,a",
             true,"none",json!({"available":false})),
        ] {
            let bound=runtime.verify_private_retained_semantic_message("GET",route,&HEADERS).unwrap();
            let reply=runtime.try_configured_fallback_with_selector(&bound,||Ok(defaults(enabled)),||at).unwrap().unwrap();
            assert_eq!(reply.status,200);
            assert_eq!(reply.body["results"],json!([]));
            assert_eq!(reply.body["mode_used"],mode);
            assert_eq!(reply.body["semantic"],semantic);
            assert_eq!(reply.body["coverage"]["text"]["messages"],2);
            assert_eq!(reply.body["coverage"]["semantic"]["checkpoint"],7);
            assert_eq!(reply.body["coverage"]["semantic"]["indexed_messages"],1);
            assert_eq!(reply.body["coverage"]["scope"]["live_messages"],1);
            assert_eq!(reply.body["coverage"]["scope"]["scope_conversations"],2);
        }
    }
    #[test]
    fn configured_disabled_hybrid_uses_actual_exact_rows_and_scoped_coverage() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "configured-disabled-hybrid.sqlite");
        seed(&path);
        Connection::open(&path).unwrap().execute_batch("UPDATE conversations SET account_ref='telegram:a',peer_id='42',conversation_kind='group';
          UPDATE messages SET message_id='telegram:a|42:1' WHERE rowid=10;
          UPDATE messages SET message_id='telegram:a|42:2',body='toy text A' WHERE rowid=12;
          CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT,conversation_id TEXT,kind TEXT,message_rowid INTEGER UNIQUE,text TEXT);
          CREATE VIRTUAL TABLE search_fts USING fts5(text, tokenize='trigram');
          CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
          INSERT INTO search_documents SELECT rowid+100,user_id,conversation_id,'message',rowid,lower(body || ' ' || sender) FROM messages;
          INSERT INTO search_fts(rowid,text) SELECT id,text FROM search_documents;").unwrap();
        let runtime = retained(&path);
        let bound=runtime.verify_private_retained_semantic_message("GET",
          "/v1/search?q=toy%20text&scope=message&mode=hybrid&match_type=exact&conversation_ids=a,a&limit=1&user_id=fictional-other-owner",&HEADERS).unwrap();
        let reply = runtime
            .try_configured_fallback_with_selector(&bound, || Ok(defaults(false)), Instant::now)
            .unwrap()
            .unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["results"].as_array().unwrap().len(), 1);
        assert_eq!(reply.body["results"][0]["match_type"], "exact");
        assert_eq!(reply.body["results"][0]["message_id"], "telegram:a|42:1");
        assert_eq!(reply.body["mode_used"], "text");
        assert_eq!(reply.body["semantic"]["reason"], "not_configured");
        assert_eq!(reply.body["coverage"]["scope"]["live_messages"], 1);
    }

    #[test]
    fn enabled_nonempty_and_missing_namespace_or_changed_capability_refuse() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "configured-fallback-refusal.sqlite");
        seed(&path);
        let runtime = retained(&path);
        let route="/v1/search?q=fixture&scope=message&mode=semantic&match_type=exact&conversation_ids=a,a";
        let bound = runtime
            .verify_private_retained_semantic_message("GET", route, &HEADERS)
            .unwrap();
        assert!(runtime
            .try_configured_fallback_with_selector(
                &bound,
                || Ok(defaults(true)),
                || panic!("no counts")
            )
            .unwrap()
            .is_none());
        let at = Instant::now();
        assert!(runtime
            .try_configured_fallback_with_selector(&bound, || Ok(defaults(false)), || at)
            .unwrap()
            .is_some());
        // Valid cache entries must still re-observe current namespace.
        let db = Connection::open(&path).unwrap();
        db.execute(
            "DELETE FROM search_vector_namespace_v2 WHERE user_id=?1",
            [OWNER],
        )
        .unwrap();
        assert!(runtime
            .try_configured_fallback_with_selector(
                &bound,
                || Ok(defaults(false)),
                || at + Duration::from_secs(1)
            )
            .is_err());
        db.execute(
            "UPDATE user_preferences SET value='0' WHERE user_id=?1 AND key='capability:read'",
            [OWNER],
        )
        .unwrap();
        assert!(runtime
            .try_configured_fallback_with_selector(
                &bound,
                || panic!("capability before settings"),
                || panic!("no counts")
            )
            .is_err());
    }
}
