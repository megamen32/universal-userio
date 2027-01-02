use super::*;
use serde_json::Value;

#[test]
fn legacy_config_reference_selection() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/writer_connection_policy.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let input = case["input"].as_array().unwrap();
        let policy = select(input[0].as_str(), input[1].as_str(), input[2].as_str());
        let expected = case["expected"].as_array().unwrap();
        assert_eq!(
            [
                policy.busy_timeout_ms,
                policy.wal_autocheckpoint_pages,
                policy.journal_size_limit_bytes
            ],
            [
                expected[0].as_i64().unwrap(),
                expected[1].as_i64().unwrap(),
                expected[2].as_i64().unwrap()
            ],
            "{case}"
        );
    }
    let huge = "9".repeat(4301);
    assert_eq!(
        select(Some(&huge), Some(&huge), Some(&huge)),
        select(None, None, None)
    );
}

#[test]
fn isolated_memory_matches_legacy_mode_and_readbacks() {
    let policy = select(Some("12345"), Some("1100"), Some("3000000"));
    let connection = Connection::open_in_memory().unwrap();
    let connection = apply_isolated_memory_policy(connection, policy).unwrap();
    assert_eq!(read_integer(&connection, "busy_timeout").unwrap(), 12345);
    assert_eq!(read_integer(&connection, "synchronous").unwrap(), 1);
    assert_eq!(
        read_integer(&connection, "wal_autocheckpoint").unwrap(),
        1100
    );
    assert_eq!(
        read_integer(&connection, "journal_size_limit").unwrap(),
        3000000
    );
    let mode: String = connection
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "memory");
    let connection = apply_isolated_memory_policy(connection, policy).unwrap();
    assert_eq!(
        read_integer(&connection, "journal_size_limit").unwrap(),
        3000000
    );
}

#[test]
fn unsupported_phase_and_query_only_refuse_before_policy_changes() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("PRAGMA query_only=ON").unwrap();
    let before = read_integer(&connection, "busy_timeout").unwrap();
    assert!(matches!(
        verify_isolated_memory(&connection),
        Err(PolicyError::UnsupportedFixture)
    ));
    assert_eq!(read_integer(&connection, "busy_timeout").unwrap(), before);
    assert!(matches!(
        apply_isolated_memory_policy(connection, select(None, None, None)),
        Err(PolicyError::UnsupportedFixture)
    ));

    let mut connection = Connection::open_in_memory().unwrap();
    let tx = connection.transaction().unwrap();
    assert!(matches!(
        verify_isolated_memory(&tx),
        Err(PolicyError::UnsupportedFixture)
    ));
    tx.rollback().unwrap();
    assert!(connection.is_autocommit());

    connection
        .execute_batch("ATTACH DATABASE ':memory:' AS fixture")
        .unwrap();
    assert!(matches!(
        verify_isolated_memory(&connection),
        Err(PolicyError::UnsupportedFixture)
    ));
    assert!(matches!(
        apply_isolated_memory_policy(connection, select(None, None, None)),
        Err(PolicyError::UnsupportedFixture)
    ));
}
