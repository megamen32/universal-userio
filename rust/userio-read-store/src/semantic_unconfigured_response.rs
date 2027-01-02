//! Actual identity-absent legacy message-search response. Only verified
//! retained owner/read and exact text coverage, no provider, invented
//! fingerprint/semantic coverage, or unsupported fuzzy/attachment fallback.
use super::super::configured_semantic_admission::BoundConfiguredSemanticMessage;
use super::{
    effective_identity, read_saved_fields, select_current_process_defaults, unavailable,
    NativeReadReply, PrivateCombinedReadRuntime, SelectedCoverageDefaults,
};
use crate::{
    search_coverage_projection::{
        project_search_coverage, CoverageConfiguration, TextCoverageFacts,
    },
    search_request_params::{SearchMatchType, SemanticMessageMode},
    AdmittedOwner,
};
use serde_json::json;
use std::time::Instant;

impl PrivateCombinedReadRuntime {
    pub(in super::super) fn try_private_unconfigured_semantic_response(
        &self,
        bound: &BoundConfiguredSemanticMessage<'_, '_>,
    ) -> Result<Option<NativeReadReply>, NativeReadReply> {
        self.try_unconfigured_with_selector(bound, select_current_process_defaults, Instant::now)
    }

    // The test seam supplies only fictional deployment selection and clock,
    // never caller owner, coverage, configuration result or an effect.
    fn try_unconfigured_with_selector(
        &self,
        bound: &BoundConfiguredSemanticMessage<'_, '_>,
        mut select: impl FnMut() -> Result<SelectedCoverageDefaults, NativeReadReply>,
        clock: impl FnOnce() -> Instant,
    ) -> Result<Option<NativeReadReply>, NativeReadReply> {
        let (_, parameters) = bound.rechecked_metadata_inputs(self)?;
        let empty = !parameters.has_query_terms;
        if !empty && parameters.match_type != SearchMatchType::Exact {
            // Nonempty all/fuzzy remain outside this supported subset.
            return Ok(None);
        }
        let (runtime, _) = self.retained_pair();
        let store = runtime.service().store();
        let snapshot = store
            .connection
            .unchecked_transaction()
            .map_err(|_| unavailable())?;
        let (verified, params) = bound.rechecked_snapshot_coverage_owner(self, &snapshot)?;
        let selected = select()?;
        let saved = read_saved_fields(store, verified)?;
        if effective_identity(&saved, &selected)?.is_some() {
            // Disabled-but-configured and configured empty queries still
            // require actual global/scoped semantic coverage. Never claim
            // unconfigured status only because the provider is disabled.
            snapshot.rollback().map_err(|_| unavailable())?;
            return Ok(None);
        }
        let identity = verified
            .current_identity(store)
            .map_err(|_| unavailable())?;
        let owner = AdmittedOwner::from_admission(identity.user_id()).ok_or_else(unavailable)?;
        let scope: Vec<_> = params.conversation_ids.iter().map(String::as_str).collect();
        let mut cache = runtime
            .search_text_coverage_cache
            .try_borrow_mut()
            .map_err(|_| unavailable())?;
        let mut pending =
            cache.observe_text_in_snapshot(store, verified, &snapshot, None, clock())?;
        let text = TextCoverageFacts {
            owner: identity.user_id(),
            fingerprint: None,
            messages: pending.counts.messages,
            conversations: pending.counts.conversations,
            age: pending.age,
        };
        let coverage = project_search_coverage(
            &owner,
            CoverageConfiguration::NotConfigured,
            &scope,
            Some(&text),
            None,
            None,
        )
        .map_err(|_| unavailable())?;
        let results = if !empty && params.mode == SemanticMessageMode::Hybrid {
            bound.project_private_hybrid_fallback_in_snapshot(self, &snapshot, &owner)?
        } else {
            Vec::new()
        };
        // Reobserve actual owner/mask and missing identity before publishing
        // a cache miss. An environment change may not yield false absence.
        let (after, after_params) = bound.rechecked_snapshot_coverage_owner(self, &snapshot)?;
        let after_saved = read_saved_fields(store, after)?;
        if after_params != params || effective_identity(&after_saved, &select()?)?.is_some() {
            return Err(unavailable());
        }
        snapshot.rollback().map_err(|_| unavailable())?;
        self.recheck_private_retained_semantic_message(bound)?;
        cache.publish_text(&mut pending);

        let (semantic, mode_used) = if empty {
            (json!({"available": false}), "none")
        } else {
            (
                json!({"available": false, "reason": "not_configured"}),
                "text",
            )
        };
        Ok(Some(NativeReadReply {
            status: 200,
            body: json!({
                "results": results, "scope": "message", "coverage": coverage,
                "semantic": semantic, "mode_used": mode_used,
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::super::tests::{configured_metadata::configured_fixture, Fixture};
    use super::super::select_defaults;
    use super::*;
    use crate::{
        auth_startup_config::fictional_auth_startup,
        read_process_startup::{combined_selection::fictional_pair, select_startup},
    };
    use rusqlite::Connection;
    use std::path::Path;
    const HEADERS: [(&str, &str); 1] = [("authorization", "Bearer fictional-no-semantic")];

    fn retained(path: &Path) -> PrivateCombinedReadRuntime {
        let selected = select_startup(|name| match name {
            "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
            "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
            _ => panic!("unexpected fictional selector"),
        })
        .unwrap();
        fictional_pair(
            selected,
            fictional_auth_startup("fictional-no-semantic", "").unwrap(),
        )
        .unwrap()
        .open_combined_read_runtime()
        .unwrap()
    }
    fn setup(path: &Path) {
        let db = Connection::open(path).unwrap();
        db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read';
          UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:download';
          CREATE TABLE IF NOT EXISTS user_search_settings(user_id TEXT PRIMARY KEY,enabled INTEGER NOT NULL DEFAULT 0,qdrant_url TEXT NOT NULL DEFAULT '',qdrant_collection TEXT NOT NULL DEFAULT '',embedding_url TEXT NOT NULL DEFAULT '',embedding_model TEXT NOT NULL DEFAULT '',dimensions INTEGER NOT NULL DEFAULT 2048);
          INSERT INTO user_search_settings(user_id,qdrant_url,qdrant_collection,embedding_url,embedding_model) VALUES('fictional-other-owner','fake-q','fake-c','fake-e','fake-m');
          INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind)
             VALUES('fictional-configured-owner','chat','key','route','telegram','Fictional group',1,'telegram:a','42','group'),
                   ('fictional-other-owner','chat','key','route','telegram','Foreign group',1,'telegram:a','42','group');
          INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,deleted_at)
             VALUES('fictional-configured-owner','telegram','fictional-visible','chat','Fiction','toy text',1,NULL),
                   ('fictional-configured-owner','telegram','fictional-deleted','chat','Fiction','toy deleted',1,2),
                   ('fictional-configured-owner','telegram','fictional-empty','chat','Fiction','   ',1,NULL),
                   ('fictional-other-owner','telegram','foreign-visible','chat','Foreign','toy foreign',1,NULL);").unwrap();
    }
    fn absent() -> Result<SelectedCoverageDefaults, NativeReadReply> {
        select_defaults(|_| None)
    }
    fn configured() -> Result<SelectedCoverageDefaults, NativeReadReply> {
        select_defaults(|name| match name {
            "USERIO_SEARCH_QDRANT_URL"
            | "USERIO_SEARCH_QDRANT_COLLECTION"
            | "USERIO_SEARCH_EMBEDDING_URL"
            | "USERIO_SEARCH_EMBEDDING_MODEL" => Some("fictional-configured".into()),
            _ => None,
        })
    }

    fn seed_exact_index(path: &Path) {
        let db = Connection::open(path).unwrap();
        db.execute_batch("UPDATE messages SET message_id='telegram:a|42:1' WHERE message_id='fictional-visible';
          UPDATE messages SET message_id='telegram:a|42:2',body='toy text' WHERE message_id='foreign-visible';
          CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT,conversation_id TEXT,kind TEXT,message_rowid INTEGER UNIQUE,text TEXT);
          CREATE VIRTUAL TABLE search_fts USING fts5(text, tokenize='trigram');
          CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
          INSERT INTO search_documents SELECT rowid+100,user_id,conversation_id,'message',rowid,lower(body || ' ' || sender) FROM messages;
          INSERT INTO search_fts(rowid,text) SELECT id,text FROM search_documents;").unwrap();
    }

    #[test]
    fn missing_config_hybrid_returns_current_exact_only_and_no_stale_index_refill() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "unconfigured-hybrid.sqlite");
        setup(&path);
        seed_exact_index(&path);
        let runtime = retained(&path);
        let bound=runtime.verify_private_retained_semantic_message("GET",
            "/v1/search?q=toy%20text&scope=message&mode=hybrid&match_type=exact&conversation_ids=chat&limit=1&user_id=fictional-other-owner",&HEADERS).unwrap();
        let at = Instant::now();
        let reply = runtime
            .try_unconfigured_with_selector(&bound, absent, || at)
            .unwrap()
            .unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["results"].as_array().unwrap().len(), 1);
        assert_eq!(reply.body["results"][0]["match_type"], "exact");
        assert_eq!(reply.body["results"][0]["message_id"], "telegram:a|42:1");
        assert_eq!(reply.body["mode_used"], "text");
        assert_eq!(reply.body["semantic"]["reason"], "not_configured");
        // Current body no longer matches stale exact document; do not emit
        // or replace with the same-query foreign message.
        Connection::open(&path).unwrap().execute("UPDATE messages SET body='different' WHERE user_id='fictional-configured-owner' AND message_id='telegram:a|42:1'",[]).unwrap();
        let reply = runtime
            .try_unconfigured_with_selector(&bound, absent, || at)
            .unwrap()
            .unwrap();
        assert_eq!(reply.body["results"], json!([]));
        assert_eq!(reply.body["mode_used"], "text");
    }

    #[test]
    fn exact_absence_empty_and_nonconfigured_have_real_text_only_coverage() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "unconfigured-response.sqlite");
        setup(&path);
        let runtime = retained(&path);
        let now = Instant::now();
        for (route, mode, semantic) in [
            (
                "/v1/search?q=&scope=message&mode=hybrid&match_type=exact&conversation_ids=a,b,a",
                "none",
                json!({"available":false}),
            ),
            (
                "/v1/search?q=fixture&scope=message&mode=semantic&match_type=exact",
                "text",
                json!({"available":false,"reason":"not_configured"}),
            ),
        ] {
            let bound = runtime
                .verify_private_retained_semantic_message("GET", route, &HEADERS)
                .unwrap();
            let reply = runtime
                .try_unconfigured_with_selector(&bound, absent, || now)
                .unwrap()
                .unwrap();
            assert_eq!(reply.status, 200);
            assert_eq!(reply.body["results"], json!([]));
            assert_eq!(reply.body["mode_used"], mode);
            assert_eq!(reply.body["semantic"], semantic);
            assert_eq!(reply.body["coverage"].as_object().unwrap().len(), 1);
            assert_eq!(reply.body["coverage"]["text"]["exact"], true);
            assert_eq!(reply.body["coverage"]["text"]["messages"], 1);
            assert_eq!(reply.body["coverage"]["text"]["conversations"], 1);
            if mode == "text" {
                assert_eq!(reply.body["coverage"]["text"]["age_seconds"], 0);
            } else {
                assert!(reply.body["coverage"]["text"].get("age_seconds").is_none());
            }
        }
    }

    #[test]
    fn configured_missing_proof_changed_defaults_and_unsupported_fuzzy_refuse() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "unconfigured-refusal.sqlite");
        setup(&path);
        let runtime = retained(&path);
        let bound = runtime
            .verify_private_retained_semantic_message(
                "GET",
                "/v1/search?q=fixture&scope=message&mode=semantic&match_type=exact",
                &HEADERS,
            )
            .unwrap();
        assert!(runtime
            .try_unconfigured_with_selector(&bound, configured, Instant::now)
            .unwrap()
            .is_none());
        let mut calls = 0;
        assert!(runtime
            .try_unconfigured_with_selector(
                &bound,
                || {
                    calls += 1;
                    if calls == 1 {
                        absent()
                    } else {
                        configured()
                    }
                },
                Instant::now
            )
            .is_err());
        let hybrid = runtime
            .verify_private_retained_semantic_message(
                "GET",
                "/v1/search?q=fixture&scope=message&mode=hybrid&match_type=fuzzy",
                &HEADERS,
            )
            .unwrap();
        assert!(runtime
            .try_unconfigured_with_selector(
                &hybrid,
                || panic!("no selection"),
                || panic!("no count")
            )
            .unwrap()
            .is_none());
        let db = Connection::open(&path).unwrap();
        db.execute("UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:read'", []).unwrap();
        assert!(runtime
            .try_unconfigured_with_selector(
                &bound,
                || panic!("capability must precede config"),
                || panic!("no count")
            )
            .is_err());
    }
}
