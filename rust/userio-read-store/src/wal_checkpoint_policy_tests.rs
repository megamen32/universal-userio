use super::*;

struct FakeEffect {
    statements: Vec<&'static str>,
    row: Option<(i64, i64, i64)>,
}

impl FakeEffect {
    fn observe(&mut self, mode: WalCheckpointMode) -> (i64, i64, i64) {
        self.statements.push(mode.fixed_statement());
        map_wal_checkpoint_result(self.row)
    }
}

#[test]
fn legacy_typed_mode_allowlist_and_fake_result_mapping() {
    let connection = Connection::open_in_memory().unwrap();
    for (raw, expected, statement) in [
        (
            None,
            WalCheckpointMode::Passive,
            "PRAGMA wal_checkpoint(PASSIVE)",
        ),
        (
            Some(""),
            WalCheckpointMode::Passive,
            "PRAGMA wal_checkpoint(PASSIVE)",
        ),
        (
            Some("pAsSiVe"),
            WalCheckpointMode::Passive,
            "PRAGMA wal_checkpoint(PASSIVE)",
        ),
        (
            Some("paſſive"),
            WalCheckpointMode::Passive,
            "PRAGMA wal_checkpoint(PASSIVE)",
        ),
        (
            Some("TrUnCaTe"),
            WalCheckpointMode::Truncate,
            "PRAGMA wal_checkpoint(TRUNCATE)",
        ),
    ] {
        let mode = select_wal_checkpoint_policy(&connection, raw).unwrap();
        assert_eq!(mode, expected);
        for (row, result) in [(Some((1, -1, 8)), (1, -1, 8)), (None, (0, 0, 0))] {
            let mut effect = FakeEffect {
                statements: vec![],
                row,
            };
            assert_eq!(effect.observe(mode), result);
            assert_eq!(effect.statements, vec![statement]);
        }
    }
}

#[test]
fn invalid_modes_refuse_before_fake_dispatch() {
    assert_eq!(
        WalCheckpointPolicyError::UnsupportedMode.to_string(),
        "unsupported WAL checkpoint mode"
    );
    let connection = Connection::open_in_memory().unwrap();
    for raw in ["FULL", "RESTART", " PASSIVE", "TRUNCATE ", "PASSIVE;"] {
        assert!(matches!(
            select_wal_checkpoint_policy(&connection, Some(raw)),
            Err(WalCheckpointPolicyError::UnsupportedMode)
        ));
    }
}

#[test]
fn nonisolated_connection_cannot_select_policy() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch("ATTACH ':memory:' AS toy_extra")
        .unwrap();
    assert!(matches!(
        select_wal_checkpoint_policy(&connection, None),
        Err(WalCheckpointPolicyError::NotIsolated)
    ));
}
