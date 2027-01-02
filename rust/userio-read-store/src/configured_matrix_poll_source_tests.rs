use super::*;
use crate::configured_auth_match::configured_service_match;
use rusqlite::Connection;

#[test]
fn exact_configured_owner_scope_cursor_absence_and_registered_reference_fictional() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT);
        CREATE TABLE settings(key TEXT,value TEXT);
        CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT);
        CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
        INSERT INTO users VALUES('fictional-owner','fixture-display','owner');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
        INSERT INTO provider_accounts VALUES
          ('fictional-owner','matrix:0000000000000000000000000001','matrix','@a:fixture.invalid',1,1,'connector:aaaaaaaabbbbbbbbcccccccc'),
          ('fictional-owner','matrix:0000000000000000000000000002','matrix','@b:fixture.invalid',1,1,'connector:ddddddddeeeeeeeeffffffff'),
          ('fictional-owner','matrix','matrix','@legacy:fixture.invalid',1,1,'env:USERIO_MATRIX_ACCESS_TOKEN'),
          ('other','matrix:0000000000000000000000000001','matrix','@foreign:fixture.invalid',1,1,'connector:gggggggghhhhhhhhiiiiiiii');
        INSERT INTO user_preferences VALUES('fictional-owner','source_cursor:matrix:0000000000000000000000000002','',0);
        INSERT INTO user_preferences VALUES('other','source_cursor:matrix:0000000000000000000000000001','foreign',0);
        PRAGMA query_only=ON;").unwrap();
    let store = ReadStore { connection: c };
    let owner = store
        .observe_configured_owner(
            configured_service_match("Bearer fictional-matrix", "fictional-matrix")
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    let observed = owner
        .observe_configured_matrix_poll_sources(&store)
        .unwrap();
    assert_eq!(observed.rows.len(), 2);
    assert!(observed.rows[0].cursor.is_none());
    assert_eq!(observed.rows[1].cursor.as_deref(), Some(""));
    assert!(observed.recheck().is_ok());
    store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE provider_accounts SET credential_ref='connector:aaaaaaaaaaaaaaaaaaaaaaaa' WHERE user_id='fictional-owner' AND id='matrix:0000000000000000000000000001'; PRAGMA query_only=ON;").unwrap();
    assert_eq!(observed.recheck(), Err(MatrixPollSourceError::Changed));
    store.connection.execute_batch("PRAGMA query_only=OFF; INSERT INTO user_preferences VALUES('fictional-owner','capability:read','false',0); PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        observed.recheck(),
        Err(MatrixPollSourceError::ReadUnavailable)
    );
}
#[test]
fn exact_legacy_connector_reference_and_generated_matrix_account_shapes() {
    assert!(OpaqueConnectorRef::parse("connector:aaaaaaaaaaaaaaaaaaaaaaaa".into()).is_ok());
    for bad in [
        "connector:short",
        "connector:../../not-a-path",
        "connector:AAAAAAAAAAAAAAAAAAAAAAAA",
        "env:aaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        assert!(OpaqueConnectorRef::parse(bad.into()).is_err());
    }
    assert!(canonical_account_id("matrix:0123456789abcdef0123456789ab"));
    assert!(!canonical_account_id("matrix"));
}
