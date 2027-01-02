use super::*;
use rusqlite::Connection;

fn fixture() -> ReadStore {
    fixture_with_extra("")
}

pub(super) fn fixture_with_extra(extra: &str) -> ReadStore {
    fixture_on(Connection::open_in_memory().unwrap(), extra)
}
pub(super) fn fixture_on(db: Connection, extra: &str) -> ReadStore {
    db.execute_batch(
        "CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_key TEXT,route_id TEXT,
         source TEXT,sender TEXT,updated_at REAL,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,
         identity_id TEXT,response_mode TEXT,PRIMARY KEY(user_id,id));
         CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
         CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,is_explicit INTEGER,updated_at REAL,
         PRIMARY KEY(user_id,source,sender));
         CREATE TABLE search_profiles(user_id TEXT,conversation_id TEXT,username TEXT,first_name TEXT,last_name TEXT,
         phone TEXT,PRIMARY KEY(user_id,conversation_id));
         CREATE TABLE telegram_history_state(user_id TEXT,account_ref TEXT,peer_id TEXT,oldest_id INTEGER,
         complete INTEGER,fetched_count INTEGER,updated_at REAL,PRIMARY KEY(user_id,account_ref,peer_id));
         CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,
         direction TEXT,received_at REAL,seen_at REAL,edited_at REAL,provider_read INTEGER,outbox_receipt TEXT,
         deleted_at REAL,PRIMARY KEY(user_id,source,message_id));
         CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,
         content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
         transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
         PRIMARY KEY(user_id,source,message_id,idx));
         CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,body TEXT,status TEXT,created_at REAL,
         outbox_receipt TEXT,sending_at REAL,delivery_state TEXT NOT NULL DEFAULT '',
         delivery_attempts INTEGER NOT NULL DEFAULT 0,delivery_next_check_at REAL,
         delivery_last_checked_at REAL,delivery_reason TEXT NOT NULL DEFAULT '',
         delivery_evidence_json TEXT NOT NULL DEFAULT '{}',PRIMARY KEY(user_id,id));
         CREATE INDEX drafts_conversation_idx ON drafts(user_id,conversation_id,created_at);
         CREATE TABLE draft_context_snapshots(user_id TEXT,draft_id TEXT,conversation_id TEXT,context_json TEXT,PRIMARY KEY(user_id,draft_id));
         CREATE TABLE draft_delivery_reconciliation_events(event_id INTEGER PRIMARY KEY,user_id TEXT,draft_id TEXT,
         checked_at REAL,automatic INTEGER,previous_status TEXT,previous_delivery_state TEXT,new_status TEXT,
         new_delivery_state TEXT,resolution TEXT,reason TEXT,evidence_json TEXT);",
    ).unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/ordinary_history_enrichment.sql"
    ))
    .unwrap();
    db.execute_batch(extra).unwrap();
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    ReadStore { connection: db }
}

#[test]
fn actual_legacy_stored_message_and_header_fields_in_order() {
    let store = fixture();
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/ordinary_history_enrichment.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        let admitted = AdmittedOrdinaryHistory {
            owner: &owner,
            read: ReadCapabilityFact::Enabled,
            raw_conversation_id: case["id"].as_str().unwrap(),
        };
        let observed = store.ordinary_enriched_history(&admitted).unwrap();
        match observed {
            EnrichedStoredHistory::Missing => assert_eq!(case["outcome"], "missing"),
            EnrichedStoredHistory::UnsupportedPhone => assert_eq!(case["outcome"], "phone"),
            EnrichedStoredHistory::Stored { header, messages } => {
                assert_eq!(case["outcome"], "stored");
                assert_eq!(header, case["header"]);
                assert_eq!(json!(messages), case["messages"]);
                assert!(header.get("drafts").is_none());
            }
        }
    }
}

#[test]
fn refusal_before_lookup_and_missing_is_not_storage_error() {
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    for read in [ReadCapabilityFact::Disabled, ReadCapabilityFact::Unverified] {
        let admitted = AdmittedOrdinaryHistory {
            owner: &owner,
            read,
            raw_conversation_id: "missing",
        };
        assert!(matches!(
            store.ordinary_enriched_history(&admitted),
            Err(OrdinaryEnrichmentError::ReadCapabilityDisabled
                | OrdinaryEnrichmentError::ReadCapabilityUnverified)
        ));
    }
    let admitted = AdmittedOrdinaryHistory {
        owner: &owner,
        read: ReadCapabilityFact::Enabled,
        raw_conversation_id: "missing",
    };
    assert!(matches!(
        store.ordinary_enriched_history(&admitted),
        Err(OrdinaryEnrichmentError::Storage(_))
    ));
    assert_eq!(
        fixture().ordinary_enriched_history(&admitted).unwrap(),
        EnrichedStoredHistory::Missing
    );
}
