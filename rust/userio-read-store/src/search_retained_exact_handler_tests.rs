//! Actual retained private handler with fictional selector/clock and store.
//! Existing handler/coverage facts are exercised, never a fixture envelope.
use super::super::super::super::tests::{configured_metadata::configured_fixture, Fixture};
use super::super::{select_defaults, SelectedCoverageDefaults};
use super::*;
use crate::{
    auth_startup_config::fictional_auth_startup,
    read_process_startup::{combined_selection::fictional_pair, select_startup},
    read_startup_config::ReadDependencyState,
};
use rusqlite::Connection;
use serde_json::json;
use std::{fs, path::Path};

const HEADERS: [(&str, &str); 1] = [("authorization", "Bearer fictional-retained-search")];
const ROUTE: &str = "/v1/search?q=alpha&scope=message&mode=text&match_type=exact";
const EMPTY: &str = "/v1/search?scope=message&mode=text&match_type=exact";

fn retained(path: &Path) -> PrivateCombinedReadRuntime {
    let read = select_startup(|name| match name {
        "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
        "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
        _ => panic!("unexpected fictional selector"),
    })
    .unwrap();
    fictional_pair(
        read,
        fictional_auth_startup("fictional-retained-search", "").unwrap(),
    )
    .unwrap()
    .open_combined_read_runtime()
    .unwrap()
}

fn unconfigured() -> SelectedCoverageDefaults {
    select_defaults(|_| None).unwrap()
}
fn configured() -> SelectedCoverageDefaults {
    select_defaults(|name| match name {
        "USERIO_SEARCH_QDRANT_URL" => Some("fixture-q".into()),
        "USERIO_SEARCH_QDRANT_COLLECTION" => Some("fixture-c".into()),
        "USERIO_SEARCH_EMBEDDING_URL" => Some("fixture-e".into()),
        "USERIO_SEARCH_EMBEDDING_MODEL" => Some("fixture-m".into()),
        _ => None,
    })
    .unwrap()
}

// Test-only selector and fixed clock; otherwise call the same actual
// admission, configuration producer, cache and existing handler source.
fn serve_fixture(
    runtime: &PrivateCombinedReadRuntime,
    method: &str,
    route: &str,
    headers: &[(&str, &str)],
    defaults: &SelectedCoverageDefaults,
) -> NativeReadReply {
    let bound = match runtime.verify_private_retained_search_at(method, route, headers, 10.0) {
        Ok(bound) => bound,
        Err(reply) => return reply,
    };
    let observed = match runtime.observe_with_selected_coverage_defaults(&bound, defaults) {
        Ok(observed) => observed,
        Err(reply) => return reply,
    };
    observed.finish_private_retained_exact_search()
}

fn seed(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read';
        UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:download';
        CREATE TABLE IF NOT EXISTS user_search_settings (
            user_id TEXT PRIMARY KEY,qdrant_url TEXT NOT NULL DEFAULT '',qdrant_collection TEXT NOT NULL DEFAULT '',
            embedding_url TEXT NOT NULL DEFAULT '',embedding_model TEXT NOT NULL DEFAULT '',dimensions INTEGER NOT NULL DEFAULT 2048);
        CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
            kind TEXT NOT NULL,message_rowid INTEGER UNIQUE,text TEXT NOT NULL);
        CREATE VIRTUAL TABLE search_fts USING fts5(text,content='search_documents',content_rowid='id',tokenize='trigram');
        CREATE TABLE message_attachments(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,idx INTEGER NOT NULL,
            kind TEXT NOT NULL,content_type TEXT NOT NULL,filename TEXT NOT NULL,size INTEGER,src TEXT,
            attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
            PRIMARY KEY(user_id,source,message_id,idx));
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind)
            VALUES('fictional-configured-owner','chat','key','route','telegram','Fictional group',1,'telegram:a','42','group'),
                  ('fictional-other-owner','chat','key','route','telegram','Foreign group',1,'telegram:a','42','group');
        INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,received_at)
            VALUES(10,'fictional-configured-owner','telegram','telegram:a|42:1','chat','Fictional author','Alpha fixture',10),
                  (11,'fictional-other-owner','telegram','telegram:a|42:2','chat','Foreign author','Alpha foreign',11);
        INSERT INTO search_documents VALUES
            (101,'fictional-configured-owner','chat','message',10,'alpha fixture fictional author'),
            (102,'fictional-other-owner','chat','message',11,'alpha foreign foreign author');
        INSERT INTO search_fts(rowid,text) SELECT id,text FROM search_documents;
        INSERT INTO workspace_chat_rules(user_id,conversation_id,action,reason,created_at,updated_at)
            VALUES('fictional-configured-owner','chat','allow','fictional allow',1,1),
                  ('fictional-other-owner','chat','ignore','fictional deny',1,1);").unwrap();
}

#[test]
fn actual_existing_exact_handler_returns_only_same_owner_and_actual_coverage() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "retained-exact.sqlite");
    seed(&path);
    let before = fs::read(&path).unwrap();
    let runtime = retained(&path);
    let defaults = unconfigured();
    let target = format!("{ROUTE}&user_id=fictional-other-owner");
    let reply = serve_fixture(&runtime, "GET", &target, &HEADERS, &defaults);
    assert_eq!(reply.status, 200, "{}", reply.body);
    let items = reply.body["results"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["message_id"], "telegram:a|42:1");
    assert_eq!(items[0]["analysis_policy"]["allowed"], true);
    assert_eq!(reply.body["scope"], "message");
    assert_eq!(reply.body["mode_used"], "text");
    assert_eq!(
        reply.body["semantic"],
        json!({"available":false,"reason":"not_requested"})
    );
    assert_eq!(
        reply.body["coverage"],
        json!({"text":{"messages":1,"conversations":1,"exact":true}})
    );
    assert!(reply.body.get("ok").is_none());
    // The ordinary verified configured route is now wired to this same
    // owner-scoped search contract, not an unsupported-route placeholder.
    let actual = runtime.serve_private_configured_request("GET", &target, &HEADERS);
    assert_eq!(actual.status,200,"{}",actual.body);
    let actual_items=actual.body["results"].as_array().unwrap();
    assert_eq!(actual_items.len(),1);
    assert_eq!(actual_items[0]["message_id"],"telegram:a|42:1");
    assert_eq!(actual_items[0]["analysis_policy"]["allowed"],true);
    assert_eq!(actual.body["scope"],"message");
    assert_eq!(actual.body["mode_used"],"text");
    assert_eq!(actual.body["coverage"]["text"]["messages"],1);
    assert_eq!(actual.body["coverage"]["text"]["conversations"],1);
    assert_eq!(actual.body["semantic"],reply.body["semantic"]);
    assert_eq!(runtime.serve_private_configured_request("POST", ROUTE, &HEADERS).status,403);
    assert_eq!(runtime.serve_private_configured_request("GET", ROUTE, &[]).status,503);
    assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn actual_handler_reuses_cache_on_exact_same_owner_and_empty_query_mode() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "retained-exact-cache.sqlite");
    seed(&path);
    let runtime = retained(&path);
    let defaults = unconfigured();
    let first = serve_fixture(&runtime, "GET", EMPTY, &HEADERS, &defaults);
    assert_eq!(first.status, 200, "{}", first.body);
    assert_eq!(first.body["mode_used"], "none");
    assert_eq!(first.body["results"], json!([]));
    assert_eq!(first.body["semantic"], json!({"available":false}));
    assert_eq!(first.body["coverage"]["text"]["messages"], 1);
    let db = Connection::open(&path).unwrap();
    db.execute("INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at)
        VALUES('fictional-configured-owner','telegram','telegram:a|42:3','chat','Fixture','new',12)",[]).unwrap();
    drop(db);
    let next = serve_fixture(&runtime, "GET", EMPTY, &HEADERS, &defaults);
    assert_eq!(next.status, 200, "{}", next.body);
    assert_eq!(next.body["coverage"]["text"]["messages"], 1);
    assert!(
        next.body["coverage"]["text"]["age_seconds"]
            .as_u64()
            .unwrap()
            < 30
    );
}

#[test]
fn configured_semantic_missing_refuses_before_count_or_search_sql() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "retained-exact-semantic.sqlite");
    seed(&path);
    let runtime = retained(&path);
    // A count/search attempt now fails in this disposable fixture. The
    // configured missing-semantic branch returns the exact existing
    // "search unavailable" refusal before touching either query.
    let db = Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE messages; DROP TABLE search_documents;")
        .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let reply = serve_fixture(&runtime, "GET", ROUTE, &HEADERS, &configured());
    assert_eq!(
        reply,
        NativeReadReply {
            status: 503,
            body: json!({"error":"search unavailable"})
        }
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn actual_auth_target_and_read_capability_refusals_precede_query() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "retained-exact-denied.sqlite");
    seed(&path);
    let runtime = retained(&path);
    let defaults = unconfigured();
    assert_eq!(
        serve_fixture(&runtime, "POST", ROUTE, &HEADERS, &defaults).status,
        403
    );
    assert_eq!(
        serve_fixture(&runtime, "GET", "/v1/search/settings", &HEADERS, &defaults).status,
        403
    );
    assert_eq!(
        serve_fixture(&runtime, "GET", ROUTE, &[], &defaults).status,
        503
    );
    assert_eq!(
        serve_fixture(
            &runtime,
            "GET",
            "/v1/search?scope=message&mode=text&match_type=invalid",
            &HEADERS,
            &defaults
        )
        .status,
        400
    );
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:read'",[]).unwrap();
    drop(db);
    let reply = serve_fixture(
        &runtime,
        "GET",
        "/v1/search?match_type=invalid",
        &HEADERS,
        &defaults,
    );
    assert_eq!(
        reply,
        NativeReadReply {
            status: 403,
            body: json!({"error":"read_capability_disabled"})
        }
    );
    assert_eq!(runtime.serve_private_configured_request("GET", ROUTE, &HEADERS),
        NativeReadReply { status:403,body:json!({"error":"read_capability_disabled"}) });
}

#[test]
fn stale_observed_request_refuses_instead_of_old_cache_or_page() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "retained-exact-stale.sqlite");
    seed(&path);
    let runtime = retained(&path);
    let bound = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    let defaults = unconfigured();
    let observed = runtime
        .observe_with_selected_coverage_defaults(&bound, &defaults)
        .unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:download'",[]).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    assert_eq!(observed.finish_private_retained_exact_search().status, 503);
    assert_eq!(fs::read(&path).unwrap(), before);
}
