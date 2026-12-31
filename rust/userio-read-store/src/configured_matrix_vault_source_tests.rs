use super::super::OpaqueConnectorRef;
use super::*;
fn row() -> MatrixPollRow {
    let owner = "fictional-owner";
    let homeserver = "https://fixture.invalid";
    let matrix_user = "@fixture:fixture.invalid";
    let hash = format!(
        "{:x}",
        Sha256::digest(format!("{owner}\0{homeserver}\0{matrix_user}").as_bytes())
    );
    MatrixPollRow {
        owner: owner.into(),
        account_id: format!("matrix:{}", &hash[..28]),
        own_user: matrix_user.into(),
        reference: OpaqueConnectorRef::parse("connector:aaaaaaaaaaaaaaaaaaaaaaaa".into())
            .ok()
            .unwrap(),
        cursor: None,
    }
}
#[test]
fn fictional_record_validates_exact_identity_and_references_no_provider_call() {
    let row = row();
    let fixture = serde_json::json!({"provider":"matrix","user_id":row.owner,"account_id":row.account_id,
        "matrix_user_id":row.own_user,"homeserver":"https://fixture.invalid","access_token":"fictional-token","device_id":"fictional-device"});
    let bytes = serde_json::to_vec(&fixture).unwrap();
    let got = decode_record(&bytes, &row).ok().unwrap();
    assert!(got.same(&decode_record(&bytes, &row).ok().unwrap()));
    for (field, bad) in [
        ("provider", "email"),
        ("user_id", "other"),
        ("account_id", "matrix:unproved"),
        ("matrix_user_id", "@other:fixture.invalid"),
        ("homeserver", "https://other.invalid"),
        ("access_token", "bad\nheader"),
    ] {
        let mut changed = fixture.clone();
        changed[field] = serde_json::json!(bad);
        assert!(decode_record(&serde_json::to_vec(&changed).unwrap(), &row).is_err());
    }
    assert!(select_process_source(&row, |_| None).is_ok());
    assert!(
        select_process_source(&row, |key| (key == "USERIO_CONNECTION_SECRETS_DIR")
            .then(|| "/unproved".into()))
        .is_err()
    );
    assert!(
        select_process_source(&row, |key| (key == "USERIO_MATRIX_CRYPTO_ACCOUNTS")
            .then(|| format!(" other , {} ", row.account_id).into()))
        .is_err()
    );
}

#[test]
fn actual_selected_matrix_scope_loads_only_selected_row_and_drops_stale_result() {
    use crate::{
        configured_auth_match::configured_service_match,
        configured_owner_principal::configured_connected_poll_source::ConnectedPollCursor,
        ReadStore,
    };
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT);
        CREATE TABLE settings(key TEXT,value TEXT);
        CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT);
        CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
        INSERT INTO users VALUES('fictional-owner','fixture-display','owner');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
        INSERT INTO provider_accounts VALUES
          ('fictional-owner','matrix:0000000000000000000000000001','matrix','@a:fixture.invalid',1,1,'connector:aaaaaaaaaaaaaaaaaaaaaaaa'),
          ('fictional-owner','matrix:0000000000000000000000000002','matrix','@b:fixture.invalid',1,1,'connector:bbbbbbbbbbbbbbbbbbbbbbbb'),
          ('other','matrix:0000000000000000000000000001','matrix','@foreign:fixture.invalid',1,1,'connector:cccccccccccccccccccccccc');
        INSERT INTO user_preferences VALUES('fictional-owner','source_cursor:matrix:0000000000000000000000000001','since-a',0);
        INSERT INTO user_preferences VALUES('fictional-owner','source_cursor:matrix:0000000000000000000000000002','since-b',0);
        PRAGMA query_only=ON;").unwrap();
    let store = ReadStore { connection };
    let owner = store
        .observe_configured_owner(
            configured_service_match("Bearer fictional-matrix", "fictional-matrix")
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let matrix = owner
        .observe_configured_matrix_poll_sources(&store)
        .unwrap();
    let mut cursor = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut cursor).unwrap();
    let selected = matrix
        .retain_selected_matrix_slot(batch.matrix_slot(1).unwrap().unwrap())
        .unwrap();
    let mut seen = Vec::new();
    let value = selected
        .with_verified_selected_row(|row| {
            seen.push((
                row.account_id.clone(),
                row.reference.0.clone(),
                row.cursor.clone(),
            ));
            Ok(42)
        })
        .unwrap();
    assert_eq!(value, 42);
    assert_eq!(
        seen,
        vec![(
            "matrix:0000000000000000000000000002".into(),
            "connector:bbbbbbbbbbbbbbbbbbbbbbbb".into(),
            Some("since-b".into())
        )]
    );
    // Only the exact selected committed cursor may differ; another
    // account advancing or an arbitrary expected value never passes.
    store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE user_preferences SET value='opaque-next' WHERE user_id='fictional-owner' AND key='source_cursor:matrix:0000000000000000000000000002'; PRAGMA query_only=ON;").unwrap();
    assert!(selected.recheck().is_err());
    assert!(selected
        .recheck_expected_cursor(Some("opaque-next"))
        .is_ok());
    assert!(selected.recheck_expected_cursor(Some("wrong")).is_err());
    store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE user_preferences SET value='foreign-change' WHERE user_id='fictional-owner' AND key='source_cursor:matrix:0000000000000000000000000001'; PRAGMA query_only=ON;").unwrap();
    assert!(selected
        .recheck_expected_cursor(Some("opaque-next"))
        .is_err());
    store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE user_preferences SET value='since-a' WHERE key='source_cursor:matrix:0000000000000000000000000001'; UPDATE user_preferences SET value='since-b' WHERE key='source_cursor:matrix:0000000000000000000000000002'; PRAGMA query_only=ON;").unwrap();
    let changed=selected.with_verified_selected_row(|_|{
        store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE provider_accounts SET credential_ref='connector:dddddddddddddddddddddddd' WHERE user_id='fictional-owner' AND display_name='@b:fixture.invalid'; PRAGMA query_only=ON;").unwrap();
        Ok(99)
    });
    assert!(changed.is_err());
    let refused = selected.with_verified_selected_row(|_| -> Result<(), Error> {
        panic!("stale slot reached credential boundary")
    });
    assert!(refused.is_err());
}
