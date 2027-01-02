use super::*;
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/mcp_channels_list.sql"))
        .unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/mcp_inbox_list.sql"))
        .unwrap();
    ReadStore { connection }
}

fn selection(v: &Value) -> InboxSelection {
    InboxSelection {
        source: v["source"].as_str().map(str::to_owned),
        limit: v["limit"].as_i64().unwrap(),
        ignored: v["ignored"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_owned())
            .collect(),
    }
}

#[test]
fn actual_legacy_inbox_complete_and_pending_pages() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/mcp_inbox_list.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let args = &case["legacy"]["normalized"];
        if let Some(obs) = case.get("selection") {
            let selected = selection(obs);
            let fact = VerifiedPrimaryInbox {
                store: &store,
                owner: &owner,
                arguments: args,
                read: ReadCapabilityFact::Enabled,
                selection: &selected,
            };
            let result = store
                .project_private_mcp_inbox(TOOL, args, Some(&fact))
                .unwrap();
            let pending: Vec<_> = case["legacy"]["body"]["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| {
                    m["conversation_id"] == "old-phone"
                        || m["task_reply_association"]["reason"] == "canonical_message_ambiguous"
                })
                .collect();
            match result {
                PrivateInboxPage::Complete(body) => {
                    assert!(pending.is_empty());
                    assert_eq!(body, case["legacy"]["body"]);
                }
                PrivateInboxPage::PendingAssociation(issues) => {
                    assert!(!pending.is_empty());
                    assert_eq!(issues.len(), pending.len());
                    for (issue, expected) in issues.iter().zip(pending) {
                        assert_eq!(json!(issue.message_id), expected["message_id"]);
                        assert_eq!(json!(issue.conversation_id), expected["conversation_id"]);
                        assert_eq!(
                            issue.reason,
                            if expected["conversation_id"] == "old-phone" {
                                AssociationUnavailable::AliasOrInvalidIdentity
                            } else if expected["task_reply_association"]["reason"]
                                == "canonical_message_ambiguous"
                            {
                                AssociationUnavailable::AmbiguousOrNoncanonical
                            } else {
                                AssociationUnavailable::ExactReplyNeedsResolver
                            }
                        );
                    }
                }
            }
        } else if args.is_object() {
            if args.get("limit").is_some() {
                assert_eq!(prepare_inbox(args), Err(InboxError::Unsupported));
            } else {
                assert_eq!(
                    prepare_inbox(args),
                    Err(InboxError::Invalid(
                        "ignored_chats must contain non-empty chat ids"
                    ))
                );
            }
        }
    }
}

#[test]
fn receipt_scope_and_read_decision_precede_sql() {
    let store = fixture();
    let other = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let args = json!({"channel":"telegram","limit":1,"ignored_chats":["t-new"]});
    let observed = InboxSelection {
        source: Some("telegram".to_owned()),
        limit: 1,
        ignored: BTreeSet::from(["t-new".to_owned()]),
    };
    let mut fact = VerifiedPrimaryInbox {
        store: &store,
        owner: &owner,
        arguments: &args,
        read: ReadCapabilityFact::Enabled,
        selection: &observed,
    };
    assert_eq!(
        store.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Ok(PrivateInboxPage::Complete(json!({"ok":true,"messages":[]})))
    );
    assert_eq!(
        store.project_private_mcp_inbox(TOOL, &args, None),
        Err(InboxError::Unavailable)
    );
    assert_eq!(
        other.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Err(InboxError::Unavailable)
    );
    assert_eq!(
        store.project_private_mcp_inbox(TOOL, &args.clone(), Some(&fact)),
        Err(InboxError::Unavailable)
    );
    let mismatched = InboxSelection {
        source: Some("telegram".to_owned()),
        limit: 1,
        ignored: BTreeSet::new(),
    };
    fact.selection = &mismatched;
    assert_eq!(
        store.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Err(InboxError::Unavailable)
    );
    let blank = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    fact.store = &blank;
    fact.read = ReadCapabilityFact::Disabled;
    assert_eq!(
        blank.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Err(InboxError::Refused("read_capability_disabled"))
    );
    fact.read = ReadCapabilityFact::Unverified;
    assert_eq!(
        blank.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Err(InboxError::Unavailable)
    );
}

#[test]
fn actual_nonmax_scope_outcomes_and_foreign_decoys_match_legacy() {
    let store = fixture();
    store
        .connection
        .execute_batch(include_str!(
            "../tests/fixtures/mcp_inbox_nonmax_association.sql"
        ))
        .unwrap();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/mcp_inbox_nonmax_association.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let args = &case["legacy"]["normalized"];
        let selected = selection(&case["selection"]);
        let fact = VerifiedPrimaryInbox {
            store: &store,
            owner: &owner,
            arguments: args,
            read: ReadCapabilityFact::Enabled,
            selection: &selected,
        };
        assert_eq!(
            store.project_private_mcp_inbox(TOOL, args, Some(&fact)),
            Ok(PrivateInboxPage::Complete(case["legacy"]["body"].clone()))
        );
    }
}

#[test]
fn missing_scope_evidence_and_max_receipt_remain_pending() {
    let store = fixture();
    // Only this disposable fictional DB is altered. No production effect.
    store.connection.execute_batch("PRAGMA query_only=OFF;
        DROP TABLE task_mandate_draft_claims;
        INSERT INTO conversations VALUES ('a','max-fixture','max','fictional',NULL,99,'max:fixture','peer');
        INSERT INTO messages(user_id,source,message_id,conversation_id,body,received_at,direction,provider_reply_to)
          VALUES ('a','max','max-fixture-reply','max-fixture','fixture',99,'incoming','123');
        PRAGMA query_only=ON;").unwrap();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    for (provider, reason) in [
        ("telegram", AssociationUnavailable::ScopeEvidenceUnavailable),
        ("max", AssociationUnavailable::ExactReplyNeedsResolver),
    ] {
        let args = json!({"channel":provider,"limit":1});
        let selected = InboxSelection {
            source: Some(provider.to_owned()),
            limit: 1,
            ignored: BTreeSet::new(),
        };
        let fact = VerifiedPrimaryInbox {
            store: &store,
            owner: &owner,
            arguments: &args,
            read: ReadCapabilityFact::Enabled,
            selection: &selected,
        };
        let PrivateInboxPage::PendingAssociation(issues) = store
            .project_private_mcp_inbox(TOOL, &args, Some(&fact))
            .unwrap()
        else {
            panic!("unproved association must remain pending");
        };
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].reason, reason);
    }
}

#[test]
fn actual_max_exact_receipt_links_only_full_proven_scope() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/mcp_inbox_max_association.json"
    ))
    .unwrap();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    for case in cases.as_array().unwrap() {
        let store = fixture();
        store
            .connection
            .execute_batch(include_str!(
                "../tests/fixtures/mcp_inbox_max_association.sql"
            ))
            .unwrap();
        if let Some(mutation) = case["mutation"].as_str() {
            let change=match mutation{
                "hash"=>"UPDATE task_mandate_operations SET operation_json='{}' WHERE user_id='a'",
                "mirror"=>"UPDATE messages SET body='changed' WHERE user_id='a' AND message_id='max:fixture|200:92001'",
                "version"=>"UPDATE task_mandates SET version=3 WHERE user_id='a' AND id='m-max'",
                "binding"=>"UPDATE task_contact_qualifications SET binding_hash='wrong' WHERE user_id='a' AND id='q-max'",
                "duplicate"=>"INSERT INTO task_mandate_operations SELECT * FROM task_mandate_operations WHERE user_id='a' AND mandate_id='m-max'",
                "operation" => include_str!("../tests/fixtures/mcp_inbox_max_operation_mismatch.sql"),
                _=>panic!("unknown fixture mutation"),
            };
            store
                .connection
                .execute_batch(&format!(
                    "PRAGMA query_only=OFF; {change}; PRAGMA query_only=ON;"
                ))
                .unwrap();
        }
        let args = &case["legacy"]["normalized"];
        let selected = selection(&case["selection"]);
        let fact = VerifiedPrimaryInbox {
            store: &store,
            owner: &owner,
            arguments: args,
            read: ReadCapabilityFact::Enabled,
            selection: &selected,
        };
        let result = store
            .project_private_mcp_inbox(TOOL, args, Some(&fact))
            .unwrap();
        if case["mutation"].is_null() {
            assert_eq!(
                result,
                PrivateInboxPage::Complete(case["legacy"]["body"].clone())
            );
        } else {
            let PrivateInboxPage::PendingAssociation(issues) = result else {
                panic!("unproven or duplicate receipt cannot link");
            };
            assert_eq!(issues.len(), 1);
            assert_eq!(
                issues[0].reason,
                AssociationUnavailable::ExactReplyNeedsResolver
            );
        }
    }
}

#[test]
fn writable_fixture_without_query_only_cannot_project_even_exact_fact() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let args = json!({"channel":"telegram","limit":1});
    let observed = InboxSelection {
        source: Some("telegram".to_owned()),
        limit: 1,
        ignored: BTreeSet::new(),
    };
    let fact = VerifiedPrimaryInbox {
        store: &store,
        owner: &owner,
        arguments: &args,
        read: ReadCapabilityFact::Enabled,
        selection: &observed,
    };
    assert!(matches!(
        store.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Ok(PrivateInboxPage::Complete(_))
    ));
    store
        .connection
        .execute_batch("PRAGMA query_only=OFF;")
        .unwrap();
    assert!(!store.connection.is_readonly("main").unwrap());
    assert_eq!(
        store.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Err(InboxError::Unavailable)
    );
}

#[test]
fn ordinary_conversation_task_association_preserves_actual_ambiguous_and_absent_cases() {
    let path = std::env::temp_dir().join(format!(
        "userio-ordinary-association-{}.sqlite",
        std::process::id()
    ));
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _cleanup = Cleanup(path.clone());
    let writable = Connection::open(&path).unwrap();
    writable
        .execute_batch(include_str!("../tests/fixtures/mcp_channels_list.sql"))
        .unwrap();
    writable
        .execute_batch(include_str!("../tests/fixtures/mcp_inbox_list.sql"))
        .unwrap();
    drop(writable);
    let read =
        Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    read.execute_batch("PRAGMA query_only=ON").unwrap();
    let store = ReadStore { connection: read };
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let snapshot = store.connection.unchecked_transaction().unwrap();
    assert_eq!(
        store
            .primary_conversation_message_association_in_snapshot(
                &owner,
                "mail",
                "duplicate",
                "mail",
                &snapshot
            )
            .unwrap(),
        Some(json!({"status":"denied","reason":"canonical_message_ambiguous"}))
    );
    assert_eq!(
        store
            .primary_conversation_message_association_in_snapshot(
                &owner, "telegram", "t5", "saved", &snapshot
            )
            .unwrap(),
        None
    );
    let foreign = AdmittedOwner::from_admission("b").unwrap();
    assert!(store
        .primary_conversation_message_association_in_snapshot(
            &foreign, "telegram", "t5", "saved", &snapshot
        )
        .is_err());
}


#[test]
fn actual_max_attachment_receipt_metadata_keeps_exact_owner_and_hash_proofs() {
    use sha2::{Digest,Sha256};
    use std::collections::BTreeMap;
    let cases:Value=serde_json::from_str(include_str!("../tests/fixtures/mcp_inbox_max_association.json")).unwrap();
    let baseline=cases.as_array().unwrap().iter().find(|case|case["mutation"].is_null()).unwrap();
    let owner=AdmittedOwner::from_admission("a").unwrap();
    for (hashes, valid) in [
        (json!(["1".repeat(64)]),true),
        (json!(vec!["2".repeat(64);8]),true),
        (json!(["A".repeat(64)]),false),
        (json!(["not-a-hash"]),false),
        (json!(vec!["3".repeat(64);9]),false),
        (json!([123]),false),
    ] {
        let store=fixture();
        store.connection.execute_batch(include_str!("../tests/fixtures/mcp_inbox_max_association.sql")).unwrap();
        let raw:String=store.connection.query_row(
            "SELECT operation_json FROM task_mandate_operations WHERE user_id='a' AND mandate_id='m-max'",[],|r|r.get(0)
        ).unwrap();
        let mut operation:Value=serde_json::from_str(&raw).unwrap();
        operation["attachment_sha256"]=hashes;
        let ordered:BTreeMap<&str,&Value>=operation.as_object().unwrap().iter().map(|(key,value)|(key.as_str(),value)).collect();
        let json=serde_json::to_string(&ordered).unwrap();
        let digest=format!("{:x}",Sha256::digest(json.as_bytes()));
        // Preserve the actual owner-specific persisted receipt, canonical
        // operation hash and matching claim. No attachment content or new
        // provider evidence is manufactured; only the normalized hash list.
        store.connection.execute_batch("PRAGMA query_only=OFF;").unwrap();
        store.connection.execute("UPDATE task_mandate_operations SET operation_json=?1,operation_hash=?2 WHERE user_id='a' AND mandate_id='m-max'",rusqlite::params![json,digest]).unwrap();
        store.connection.execute("UPDATE task_mandate_draft_claims SET operation_hash=?1 WHERE user_id='a' AND mandate_id='m-max'",rusqlite::params![digest]).unwrap();
        store.connection.execute_batch("PRAGMA query_only=ON;").unwrap();
        let args=&baseline["legacy"]["normalized"];
        let selected=selection(&baseline["selection"]);
        let fact=VerifiedPrimaryInbox{store:&store,owner:&owner,arguments:args,read:ReadCapabilityFact::Enabled,selection:&selected};
        let result=store.project_private_mcp_inbox(TOOL,args,Some(&fact)).unwrap();
        if valid {
            assert_eq!(result,PrivateInboxPage::Complete(baseline["legacy"]["body"].clone()));
        } else {
            let PrivateInboxPage::PendingAssociation(issues)=result else {panic!("malformed attachment hashes must not link")};
            assert_eq!(issues.len(),1);
            assert_eq!(issues[0].reason,AssociationUnavailable::ExactReplyNeedsResolver);
        }
    }
}
