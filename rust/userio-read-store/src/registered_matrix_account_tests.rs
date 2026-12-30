use super::*;
use rusqlite::Connection;

const OWNER: &str = "fictional-owner";
const OTHER: &str = "fictional-other";
const ACCOUNT: &str = "fixture-matrix-account";

fn row() -> PublicAccountRow {
    PublicAccountRow {
        id: ACCOUNT.to_owned(),
        provider: "matrix".to_owned(),
        display_name: "fictional-matrix-display".to_owned(),
        can_read: true,
        can_reply: false,
        enabled: true,
    }
}

fn fixture(query_only: bool) -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    // The test intentionally permits duplicate rows to verify refusal even
    // if a damaged legacy schema no longer enforces the real primary key.
    connection
        .execute_batch(
            "CREATE TABLE provider_accounts(
                user_id TEXT,id TEXT,provider TEXT,display_name TEXT,
                can_read INTEGER,can_reply INTEGER,enabled INTEGER,credential_ref TEXT
            );",
        )
        .unwrap();
    if query_only {
        connection.execute_batch("PRAGMA query_only=ON").unwrap();
    }
    ReadStore { connection }
}

fn insert(store: &ReadStore, owner: &str, enabled: i64, category_marker: Option<&str>) {
    store
        .connection
        .execute(
            "INSERT INTO provider_accounts VALUES (?1,?2,'matrix','fictional-matrix-display',
             1,0,?3,?4)",
            params![owner, ACCOUNT, enabled, category_marker],
        )
        .unwrap();
}

fn freeze(store: &ReadStore) {
    store
        .connection
        .execute_batch("PRAGMA query_only=ON")
        .unwrap();
}

#[test]
fn exact_category_observation_is_bound_to_same_store_owner_and_public_row() {
    let store = fixture(false);
    insert(&store, OWNER, 1, Some("connector:fictional-category-only"));
    insert(&store, OTHER, 1, Some("connector:fictional-other-category"));
    freeze(&store);
    let admitted = AdmittedOwner::from_admission(OWNER).unwrap();
    let other = AdmittedOwner::from_admission(OTHER).unwrap();
    let row = row();
    let receipt = store
        .observe_registered_matrix_account(&admitted, &row)
        .unwrap();
    assert_eq!(
        receipt.recheck_same_registration(&store, &admitted, &row),
        Ok(())
    );
    assert_eq!(
        receipt.recheck_same_registration(&store, &other, &row),
        Err(RegisteredMatrixAccountError::ScopeMismatch)
    );
    let second = fixture(false);
    insert(&second, OWNER, 1, Some("connector:fictional-category-only"));
    freeze(&second);
    assert_eq!(
        receipt.recheck_same_registration(&second, &admitted, &row),
        Err(RegisteredMatrixAccountError::ScopeMismatch)
    );
    let total_changes: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |record| record.get(0))
        .unwrap();
    assert_eq!(total_changes, 2);
}

#[test]
fn exact_legacy_enabled_and_category_predicate_fail_closed_without_reference_output() {
    use RegisteredMatrixAccountError::*;
    let admitted = AdmittedOwner::from_admission(OWNER).unwrap();

    for (enabled, marker, accepted) in [
        (1, Some("connector:fictional"), true),
        (1, Some("Connector:fictional"), true),
        (2, Some("connector:fictional"), false),
        (1, Some("fictional-other-kind"), false),
        (1, None, false),
    ] {
        let store = fixture(false);
        insert(&store, OWNER, enabled, marker);
        freeze(&store);
        let observed = store.observe_registered_matrix_account(&admitted, &row());
        assert_eq!(observed.is_ok(), accepted);
        if !accepted {
            assert_eq!(observed.err(), Some(NotRegistered));
        }
    }

    let writable = fixture(false);
    insert(&writable, OWNER, 1, Some("connector:fictional"));
    assert_eq!(
        writable
            .observe_registered_matrix_account(&admitted, &row())
            .err(),
        Some(ReadOnlyRequired)
    );

    let missing = fixture(false);
    insert(&missing, OTHER, 1, Some("connector:fictional-other"));
    freeze(&missing);
    assert_eq!(
        missing
            .observe_registered_matrix_account(&admitted, &row())
            .err(),
        Some(MissingAccount)
    );

    let duplicate = fixture(false);
    insert(&duplicate, OWNER, 1, Some("connector:fictional"));
    insert(&duplicate, OWNER, 1, Some("connector:fictional-duplicate"));
    freeze(&duplicate);
    assert_eq!(
        duplicate
            .observe_registered_matrix_account(&admitted, &row())
            .err(),
        Some(AmbiguousAccount)
    );

    let store = fixture(false);
    insert(&store, OWNER, 1, Some("connector:fictional"));
    freeze(&store);
    let mut wrong = row();
    wrong.provider = "email".to_owned();
    assert_eq!(
        store
            .observe_registered_matrix_account(&admitted, &wrong)
            .err(),
        Some(ScopeMismatch)
    );
    let mut disabled = row();
    disabled.enabled = false;
    assert_eq!(
        store
            .observe_registered_matrix_account(&admitted, &disabled)
            .err(),
        Some(NotRegistered)
    );
}

#[test]
fn retained_observation_cannot_substitute_changed_metadata_or_category() {
    let store = fixture(false);
    insert(&store, OWNER, 1, Some("connector:fictional"));
    freeze(&store);
    let admitted = AdmittedOwner::from_admission(OWNER).unwrap();
    let original = row();
    let receipt = store
        .observe_registered_matrix_account(&admitted, &original)
        .unwrap();
    let mut mismatched = row();
    mismatched.can_reply = true;
    assert_eq!(
        receipt.recheck_same_registration(&store, &admitted, &mismatched),
        Err(RegisteredMatrixAccountError::RowChanged)
    );

    // Synthetic fixture mutation only, never actual registration data.
    store
        .connection
        .execute_batch(
            "PRAGMA query_only=OFF;
         UPDATE provider_accounts SET credential_ref='fictional-other-kind';
         PRAGMA query_only=ON;",
        )
        .unwrap();
    assert_eq!(
        receipt.recheck_same_registration(&store, &admitted, &original),
        Err(RegisteredMatrixAccountError::NotRegistered)
    );
    store
        .connection
        .execute_batch(
            "PRAGMA query_only=OFF;
         UPDATE provider_accounts SET credential_ref='connector:fictional-new-category',
                                      display_name='fictional-new-display';
         PRAGMA query_only=ON;",
        )
        .unwrap();
    assert_eq!(
        receipt.recheck_same_registration(&store, &admitted, &original),
        Err(RegisteredMatrixAccountError::RowChanged)
    );
}
