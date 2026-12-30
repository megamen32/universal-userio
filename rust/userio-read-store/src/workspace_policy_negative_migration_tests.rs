use super::*;
use rusqlite::{Connection, TransactionBehavior};

fn fixture() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE conversations(
            user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_key TEXT NOT NULL,
            source TEXT NOT NULL,account_ref TEXT NOT NULL DEFAULT '',
            peer_id TEXT NOT NULL DEFAULT '',conversation_kind TEXT NOT NULL DEFAULT 'unknown',
            PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key));
         CREATE TABLE workspace_exclusions(
            user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,source TEXT NOT NULL,
            reason TEXT NOT NULL DEFAULT '',created_at REAL NOT NULL,updated_at REAL NOT NULL,
            PRIMARY KEY(user_id,conversation_id));
         CREATE TABLE workspace_chat_rules(
            user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,action TEXT NOT NULL,
            reason TEXT NOT NULL DEFAULT '',created_at REAL NOT NULL,updated_at REAL NOT NULL,
            PRIMARY KEY(user_id,conversation_id));
         CREATE TABLE workspace_events(
            seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,source TEXT NOT NULL,
            message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
            eligible INTEGER NOT NULL DEFAULT 0,reconciled INTEGER NOT NULL DEFAULT 0,
            UNIQUE(user_id,source,message_id));",
        )
        .unwrap();
    connection
}

fn conversation(
    connection: &Connection,
    owner: &str,
    id: &str,
    key: &str,
    source: &str,
    account: &str,
    peer: &str,
    kind: &str,
) {
    connection.execute(
        "INSERT INTO conversations(user_id,id,conversation_key,source,account_ref,peer_id,conversation_kind)
         VALUES(?1,?2,?3,?4,?5,?6,?7)", params![owner,id,key,source,account,peer,kind],
    ).unwrap();
    connection
        .execute(
            "INSERT INTO workspace_events(user_id,source,message_id,conversation_id,eligible)
         VALUES(?1,?2,?3,?4,1)",
            params![owner, source, format!("fixture-event-{id}"), id],
        )
        .unwrap();
}

fn populate(connection: &Connection) {
    for (owner, id, key, source, account, peer, kind) in [
        (
            "fixture-owner",
            "dup-a",
            "legacy-a",
            "telegram",
            "fixture-account",
            "42",
            "direct",
        ),
        (
            "fixture-owner",
            "dup-b",
            "legacy-b",
            "telegram",
            "fixture-account",
            "42",
            "unknown",
        ),
        (
            "fixture-other",
            "dup-a",
            "legacy-other",
            "telegram",
            "fixture-account",
            "42",
            "direct",
        ),
        (
            "fixture-owner",
            "other-account",
            "legacy-c",
            "telegram",
            "other-account",
            "42",
            "direct",
        ),
        (
            "fixture-owner",
            "singleton",
            "legacy-s",
            "telegram",
            "fixture-account",
            "55",
            "direct",
        ),
        (
            "fixture-owner",
            "occupant",
            "telegram:fixture-account:55",
            "sms",
            "",
            "",
            "direct",
        ),
        (
            "fixture-owner",
            "malformed",
            "legacy-m",
            "telegram",
            "fixture-account",
            "4x",
            "direct",
        ),
        (
            "fixture-owner",
            "malformed-legacy-a",
            "legacy-ma",
            "telegram",
            "fixture-account",
            "--42",
            "direct",
        ),
        (
            "fixture-owner",
            "malformed-legacy-b",
            "legacy-mb",
            "telegram",
            "fixture-account",
            "--42",
            "direct",
        ),
        (
            "fixture-owner",
            "missing-account",
            "legacy-n",
            "telegram",
            "",
            "42",
            "direct",
        ),
        (
            "fixture-owner",
            "stable-group",
            "legacy-g",
            "whatsapp",
            "",
            "",
            "group",
        ),
        (
            "fixture-owner",
            "stable-channel",
            "legacy-h",
            "telegram",
            "",
            "",
            "channel",
        ),
        (
            "fixture-owner",
            "stable-bot",
            "legacy-i",
            "telegram",
            "",
            "",
            "telegram_bot",
        ),
        (
            "fixture-owner",
            "pending-unknown",
            "legacy-u",
            "email",
            "",
            "",
            "unknown",
        ),
    ] {
        conversation(connection, owner, id, key, source, account, peer, kind);
    }
    connection.execute(
        "INSERT INTO workspace_chat_rules VALUES('fixture-owner','dup-a','allow','fixture rule',1,2)",[],
    ).unwrap();
    connection.execute(
        "INSERT INTO workspace_exclusions VALUES('fixture-owner','dup-b','telegram','fixture existing exclusion',3,4)",[],
    ).unwrap();
}

fn kind_and_eligible(connection: &Connection, owner: &str, id: &str) -> (String, i64) {
    connection
        .query_row(
            "SELECT c.conversation_kind,e.eligible FROM conversations c JOIN workspace_events e
         ON e.user_id=c.user_id AND e.conversation_id=c.id WHERE c.user_id=?1 AND c.id=?2",
            params![owner, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

fn keys(connection: &Connection) -> Vec<(String, String, String)> {
    let mut statement = connection
        .prepare("SELECT user_id,id,conversation_key FROM conversations ORDER BY user_id,id")
        .unwrap();
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

#[test]
fn only_known_duplicate_owner_account_peer_and_stable_non_direct_rows_are_denied() {
    let mut connection = fixture();
    populate(&connection);
    let initial_keys = keys(&connection);
    let tx = connection.transaction().unwrap();
    let first = stage_workspace_policy_negative(&tx, 10.0).unwrap();
    assert_eq!(
        first,
        WorkspaceNegativeStage::PendingPositiveIdentityAndKeyOrderingProof {
            proven_duplicate_groups: 1,
            proven_duplicate_rows: 2,
            deferred_noncanonical_rows: 3,
            kinds_changed: 1,
            exclusions_added: 1,
            events_zeroed: 5,
        }
    );
    for id in ["dup-a", "dup-b"] {
        assert_eq!(
            kind_and_eligible(&tx, "fixture-owner", id),
            ("unknown".into(), 0)
        );
    }
    for id in [
        "other-account",
        "singleton",
        "occupant",
        "malformed",
        "malformed-legacy-a",
        "malformed-legacy-b",
        "missing-account",
    ] {
        assert_eq!(
            kind_and_eligible(&tx, "fixture-owner", id),
            ("direct".into(), 1)
        );
    }
    assert_eq!(
        kind_and_eligible(&tx, "fixture-other", "dup-a"),
        ("direct".into(), 1)
    );
    assert_eq!(
        kind_and_eligible(&tx, "fixture-owner", "pending-unknown"),
        ("unknown".into(), 1)
    );
    for (id, kind) in [
        ("stable-group", "group"),
        ("stable-channel", "channel"),
        ("stable-bot", "telegram_bot"),
    ] {
        assert_eq!(
            kind_and_eligible(&tx, "fixture-owner", id),
            (kind.into(), 0)
        );
    }
    assert_eq!(keys(&tx), initial_keys);
    let exclusions = {
        let mut statement=tx.prepare(
            "SELECT conversation_id,reason,created_at,updated_at FROM workspace_exclusions ORDER BY conversation_id"
        ).unwrap();
        let rows = statement
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(2)?,
                    r.get::<_, f64>(3)?,
                ))
            })
            .unwrap();
        rows.collect::<Result<Vec<_>, _>>().unwrap()
    };
    assert_eq!(
        exclusions,
        vec![
            ("dup-a".into(), REASON.into(), 10.0, 10.0),
            (
                "dup-b".into(),
                "fixture existing exclusion".into(),
                3.0,
                4.0
            ),
        ]
    );
    let rule:(String,String,f64,f64)=tx.query_row(
        "SELECT action,reason,created_at,updated_at FROM workspace_chat_rules WHERE user_id='fixture-owner' AND conversation_id='dup-a'",
        [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
    ).unwrap();
    assert_eq!(rule, ("allow".into(), "fixture rule".into(), 1.0, 2.0));
    let marker: i64 = tx
        .query_row("SELECT COUNT(*) FROM settings", [], |r| r.get(0))
        .unwrap();
    assert_eq!(marker, 0);
    // Repeating the partial stage preserves the original exclusion timestamp
    // and changes nothing; it still cannot certify policy completion.
    assert_eq!(
        stage_workspace_policy_negative(&tx, 20.0).unwrap(),
        WorkspaceNegativeStage::PendingPositiveIdentityAndKeyOrderingProof {
            proven_duplicate_groups: 1,
            proven_duplicate_rows: 2,
            deferred_noncanonical_rows: 3,
            kinds_changed: 0,
            exclusions_added: 0,
            events_zeroed: 0,
        }
    );
    tx.rollback().unwrap();
    assert_eq!(keys(&connection), initial_keys);
    assert_eq!(
        kind_and_eligible(&connection, "fixture-owner", "dup-a"),
        ("direct".into(), 1)
    );
    assert_eq!(
        kind_and_eligible(&connection, "fixture-owner", "stable-group"),
        ("group".into(), 1)
    );
    let exclusions: i64 = connection
        .query_row("SELECT COUNT(*) FROM workspace_exclusions", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(exclusions, 1);
}

#[test]
fn existing_legacy_marker_does_not_change_any_row_or_claim_completion() {
    let mut connection = fixture();
    populate(&connection);
    connection
        .execute("INSERT INTO settings VALUES(?1,'1')", [MARKER])
        .unwrap();
    let tx = connection.transaction().unwrap();
    assert_eq!(
        stage_workspace_policy_negative(&tx, 10.0).unwrap(),
        WorkspaceNegativeStage::ExistingMarkerObservedNoChange
    );
    assert_eq!(
        kind_and_eligible(&tx, "fixture-owner", "dup-a"),
        ("direct".into(), 1)
    );
    assert_eq!(
        kind_and_eligible(&tx, "fixture-owner", "stable-group"),
        ("group".into(), 1)
    );
    tx.rollback().unwrap();
}

#[test]
fn malformed_empty_owner_refuses_before_writing_other_candidates() {
    let mut connection = fixture();
    populate(&connection);
    conversation(
        &connection,
        "",
        "fixture-empty-owner",
        "legacy-empty",
        "telegram",
        "fixture-account",
        "42",
        "direct",
    );
    let tx = connection.transaction().unwrap();
    assert!(matches!(
        stage_workspace_policy_negative(&tx, 10.0),
        Err(WorkspaceNegativeError::MalformedRow)
    ));
    assert_eq!(
        kind_and_eligible(&tx, "fixture-owner", "dup-a"),
        ("direct".into(), 1)
    );
    tx.rollback().unwrap();
}

#[test]
fn late_exclusion_refusal_requires_caller_rollback_and_never_admits() {
    let mut connection = fixture();
    // Fictional schema retaining the known columns/key but refusing the
    // exact ambiguity reason. OR IGNORE must not be mistaken for success.
    connection
        .execute_batch(
            "DROP TABLE workspace_exclusions;
         CREATE TABLE workspace_exclusions(user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
           source TEXT NOT NULL,reason TEXT NOT NULL DEFAULT ''
           CHECK(reason<>'ambiguous legacy Telegram account and peer'),created_at REAL NOT NULL,
           updated_at REAL NOT NULL,PRIMARY KEY(user_id,conversation_id));",
        )
        .unwrap();
    populate(&connection);
    let tx = connection.transaction().unwrap();
    assert!(matches!(
        stage_workspace_policy_negative(&tx, 10.0),
        Err(WorkspaceNegativeError::UnexpectedWrite)
    ));
    // No completion returned; owning transaction rolls back even if an
    // earlier kind change occurred before refusal.
    tx.rollback().unwrap();
    assert_eq!(
        kind_and_eligible(&connection, "fixture-owner", "dup-a"),
        ("direct".into(), 1)
    );
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM workspace_exclusions", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(count, 1);
}
