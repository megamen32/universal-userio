use super::*;

fn fixture() -> ReadStore {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/bounded_context_metadata_window.sql"
    ))
    .unwrap();
    db.execute_batch(
        "ALTER TABLE messages ADD COLUMN sender TEXT NOT NULL DEFAULT 'Toy';
        UPDATE messages SET received_at=1700000000.125 WHERE rowid=7;
        CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,
        kind TEXT,content_type TEXT,filename TEXT,size INTEGER,attachment_id TEXT,
        PRIMARY KEY(user_id,source,message_id,idx));
        INSERT INTO message_attachments VALUES
        ('fictional-a','local','last',2,'document',NULL,'Toy',0,''),
        ('fictional-a','local','last',1,'image','image/toy','a',NULL,NULL),
        ('fictional-b','local','last',0,'foreign',NULL,'other',NULL,NULL),
        ('fictional-a','other','last',0,'wrong-source',NULL,'other',NULL,NULL);
        PRAGMA query_only=ON;",
    )
    .unwrap();
    ReadStore { connection: db }
}
fn selection() -> BoundedContextSelection<'static> {
    BoundedContextSelection {
        conversation_id: "old",
        current_message_id: "",
        current_message_source: "",
        current_message_rowid: None,
        before_message_id: "",
        message_limit: Some(1),
        token_limit: None,
    }
}
fn limits(owner: &str) -> Option<ObservedContextLimits<'_>> {
    Some(ObservedContextLimits {
        owner,
        message_count: 1,
        max_message_count: 10,
        token_budget: 100,
        max_token_budget: 1000,
    })
}
#[test]
fn same_owner_alias_order_fraction_and_whitelist_without_body_columns() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fictional-a").unwrap();
    let window = store
        .bounded_context_descriptor_wire(&owner, selection(), limits("fictional-a"))
        .unwrap();
    assert_eq!(window.owner, "fictional-a");
    assert_eq!(window.conversation_id, "canonical");
    assert_eq!(window.rows.len(), 1);
    let row = &window.rows[0];
    assert_eq!(row.selected.rowid, 7);
    assert!(row.attachment_list_nonempty);
    assert_eq!(
        row.metadata_wire,
        r#"{"message_rowid":7,"anchor_id":"rowid:7","source":"local","message_id":"last","sender":"Toy","direction":"incoming","received_at":1700000000.125,"body":"","attachments":[{"kind":"image","content_type":"image/toy","filename":"a"},{"kind":"document","filename":"Toy","size":0,"attachment_id":""}],"body_truncated":false}"#
    );
    assert!(!row.metadata_wire.contains("foreign"));
}
#[test]
fn wrong_limits_owner_and_zero_window_are_distinct() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fictional-a").unwrap();
    assert!(store
        .bounded_context_descriptor_wire(&owner, selection(), limits("fictional-b"))
        .is_err());
    let result = store
        .bounded_context_descriptor_wire(
            &owner,
            BoundedContextSelection {
                message_limit: Some(0),
                ..selection()
            },
            limits("fictional-a"),
        )
        .unwrap();
    assert!(result.rows.is_empty());
}

#[test]
fn actual_owner_settings_limit_descriptor_window_in_same_snapshot() {
    let store = fixture();
    store.connection.execute_batch("PRAGMA query_only=OFF;
      CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
      INSERT INTO user_preferences VALUES
        ('fictional-a','context_message_count','٢',0),
        ('fictional-a','context_max_message_count','1',0),
        ('fictional-a','context_token_budget','1_500',0),
        ('fictional-a','context_max_token_budget','50',0),
        ('fictional-a','fixture_other','ignored',0),
        ('fictional-b','context_message_count','0',0);
      PRAGMA query_only=ON;").unwrap();
    let owner = AdmittedOwner::from_admission("fictional-a").unwrap();
    let selected = store
        .bounded_context_descriptor_wire_from_owner_settings(
            &owner,
            ReadCapabilityFact::Enabled,
            BoundedContextSelection {
                message_limit: None,
                ..selection()
            },
        )
        .unwrap();
    assert_eq!((selected.message_limit, selected.token_limit), (2, 1500));
    assert_eq!(selected.window.rows.len(), 2);
    assert_eq!(selected.window.rows.last().unwrap().selected.rowid, 7);
    assert!(matches!(
        store.bounded_context_descriptor_wire_from_owner_settings(
            &owner,
            ReadCapabilityFact::Enabled,
            BoundedContextSelection {
                message_limit: Some(3),
                ..selection()
            }
        ),
        Err(DescriptorProducerError::Window(
            ContextWindowError::InvalidMessageLimit
        ))
    ));
    let other = AdmittedOwner::from_admission("fictional-b").unwrap();
    let selected = store
        .bounded_context_descriptor_wire_from_owner_settings(
            &other,
            ReadCapabilityFact::Enabled,
            BoundedContextSelection {
                message_limit: None,
                ..selection()
            },
        )
        .unwrap();
    assert_eq!(selected.message_limit, 0);
    assert!(selected.window.rows.is_empty());
}
#[test]
fn retained_limits_gate_before_schema_and_unavailable_owner_pref_refuses() {
    let owner = AdmittedOwner::from_admission("fictional-a").unwrap();
    let empty = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    assert!(matches!(
        empty.bounded_context_descriptor_wire_from_owner_settings(
            &owner,
            ReadCapabilityFact::Disabled,
            selection()
        ),
        Err(DescriptorProducerError::Read(_))
    ));
    assert!(matches!(
        empty.bounded_context_descriptor_wire_from_owner_settings(
            &owner,
            ReadCapabilityFact::Unverified,
            selection()
        ),
        Err(DescriptorProducerError::Read(_))
    ));
    let store = fixture();
    assert!(matches!(
        store.bounded_context_descriptor_wire_from_owner_settings(
            &owner,
            ReadCapabilityFact::Enabled,
            selection()
        ),
        Err(DescriptorProducerError::Preference(_))
    ));
}
