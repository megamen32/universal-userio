use super::*;
use crate::{configured_auth_match::configured_service_match, ReadStore};
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT);
        CREATE TABLE settings(key TEXT,value TEXT);
        CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT);
        CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
        INSERT INTO users VALUES('fictional-owner','fixture-display','owner');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
        INSERT INTO provider_accounts VALUES
          ('fictional-owner','matrix:0000000000000000000000000001','matrix','@a:fixture.invalid',1,1,'connector:aaaaaaaabbbbbbbbcccccccc'),
          ('other','matrix:0000000000000000000000000001','matrix','@foreign:fixture.invalid',1,1,'connector:ddddddddeeeeeeeeffffffff'),
          ('fictional-owner','ignored-sms','sms','fixture',1,1,'connector:fixture'),
          ('fictional-owner','ignored-gmail','gmail','fixture',1,1,'connector:fixture'),
          ('fictional-owner','ignored-disabled','email','fixture',1,0,'connector:fixture'),
          ('fictional-owner','ignored-local','matrix','fixture',1,1,'env:fixture');").unwrap();
    for index in 0..12 {
        c.execute("INSERT INTO provider_accounts VALUES('fictional-owner',?1,'email','fixture',?2,1,'connector:fixture')",
            rusqlite::params![format!("a-{index:02}"),i64::from(index!=0)]).unwrap();
    }
    for index in 0..8 {
        c.execute("INSERT INTO provider_accounts VALUES('fictional-owner',?1,'vk','fixture',1,1,'connector:fixture')",
            rusqlite::params![format!("z-{index:02}")]).unwrap();
    }
    c.execute_batch("PRAGMA query_only=ON;").unwrap();
    ReadStore { connection: c }
}
fn owner(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    store
        .observe_configured_owner(
            configured_service_match("Bearer fictional-poll", "fictional-poll")
                .unwrap()
                .unwrap(),
        )
        .unwrap()
}
#[test]
fn configured_owner_batch_preserves_unsupported_slots_and_exact_matrix_row() {
    let store = fixture();
    let owner = owner(&store);
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let matrix = owner
        .observe_configured_matrix_poll_sources(&store)
        .unwrap();
    let mut cursor = ConnectedPollCursor::default();
    let first = source.next_batch(&mut cursor).unwrap();
    assert_eq!(first.selected_count(), 16);
    assert_eq!(first.max_concurrent(), 4);
    assert_eq!(first.wait_after_iteration().as_secs(), 15);
    assert!(matches!(first.matrix_slot(0).unwrap(), None)); // read-disabled email still occupies a legacy slot
    assert!(matches!(first.matrix_slot(11).unwrap(), None));
    let selected = first.matrix_slot(12).unwrap().unwrap();
    let bound = matrix.retain_selected_matrix_slot(selected).unwrap();
    assert!(bound.recheck().is_ok());
    assert!(matches!(
        first.matrix_slot(16),
        Err(ConnectedOwnerPollError::SlotUnavailable)
    ));
    let second = source.next_batch(&mut cursor).unwrap();
    assert_eq!(second.selected_count(), 16);
    assert!(second.matrix_slot(0).unwrap().is_none()); // wraps at owner-local index 21
    assert!(second.matrix_slot(12).unwrap().is_none());
    store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE provider_accounts SET enabled=0 WHERE user_id='other'; PRAGMA query_only=ON;").unwrap();
    assert!(bound.recheck().is_ok());
    store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE provider_accounts SET enabled=0 WHERE user_id='fictional-owner' AND id='a-00'; PRAGMA query_only=ON;").unwrap();
    assert_eq!(source.recheck(), Err(ConnectedOwnerPollError::Changed));
    assert!(bound.recheck().is_err());
    assert!(matches!(
        source.next_batch(&mut cursor),
        Err(ConnectedOwnerPollError::Changed)
    ));
}

#[test]
fn foreign_store_selection_and_revoked_read_never_yield_a_matrix_binding() {
    let one = fixture();
    let two = fixture();
    let owner_one = owner(&one);
    let owner_two = owner(&two);
    let source = owner_one
        .observe_configured_connected_poll_source(&one)
        .unwrap();
    let matrix_other = owner_two
        .observe_configured_matrix_poll_sources(&two)
        .unwrap();
    let mut cursor = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut cursor).unwrap();
    let selected = batch.matrix_slot(12).unwrap().unwrap();
    assert!(matrix_other.retain_selected_matrix_slot(selected).is_err());
    one.connection.execute_batch("PRAGMA query_only=OFF; INSERT INTO user_preferences VALUES('fictional-owner','capability:read','false',0); PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        source.recheck(),
        Err(ConnectedOwnerPollError::ReadUnavailable)
    );
    assert!(matches!(
        batch.matrix_slot(12),
        Err(ConnectedOwnerPollError::ReadUnavailable)
    ));
}

#[test]
fn max_retained_selection_rejects_foreign_and_rotated_rows() {
    use super::super::configured_max_poll_source::retain_selected_max;
    let one = fixture();
    let two = fixture();
    for store in [&one, &two] {
        store.connection.execute_batch("PRAGMA query_only=OFF;
        INSERT INTO provider_accounts VALUES
          ('fictional-owner','0-max-disabled','max','fictional',0,1,'connector:aaaaaaaabbbbbbbbcccccccc'),
          ('fictional-owner','0-max-valid','max','fictional',1,1,'connector:aaaaaaaabbbbbbbbcccccccc'),
          ('fictional-owner','max:77','max','fictional',1,1,'connector:aaaaaaaabbbbbbbbcccccccc'),
          ('other','max:77','max','fictional',1,1,'connector:ddddddddeeeeeeeeffffffff'); PRAGMA query_only=ON;").unwrap();
    }
    let one_owner = owner(&one);
    let two_owner = owner(&two);
    let source = one_owner
        .observe_configured_connected_poll_source(&one)
        .unwrap();
    let mut cursor = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut cursor).unwrap();
    assert!(batch.max_slot(0).unwrap().is_none());
    assert!(retain_selected_max(&one, &one_owner, batch.max_slot(1).unwrap().unwrap()).is_err());
    assert!(batch.max_slot(2).unwrap().is_none());
    let slot = batch.max_slot(15).unwrap().unwrap();
    assert!(retain_selected_max(&two, &two_owner, slot).is_err());
    let retained =
        retain_selected_max(&one, &one_owner, batch.max_slot(15).unwrap().unwrap()).unwrap();
    assert!(retained.recheck().is_ok());
    one.connection.execute_batch("PRAGMA query_only=OFF; UPDATE provider_accounts SET credential_ref='connector:ddddddddeeeeeeeeffffffff' WHERE user_id='fictional-owner' AND id='max:77'; PRAGMA query_only=ON;").unwrap();
    assert!(retained.recheck().is_err());
}

#[test]
fn max_personal_cursor_is_exact_selected_owner_account_and_peer() {
    use super::super::configured_max_poll_source::retain_selected_max;
    let store = fixture();
    store.connection.execute_batch("PRAGMA query_only=OFF;
        INSERT INTO provider_accounts VALUES('fictional-owner','max:77','max','fictional',1,1,'connector:aaaaaaaabbbbbbbbcccccccc');
        INSERT INTO user_preferences VALUES
          ('fictional-owner','max-personal:max:77:9','100',0),
          ('other','max-personal:max:77:9','900',0),
          ('fictional-owner','max-personal:max:78:9','800',0),
          ('fictional-owner','max-personal:max:77:10','',0);
        PRAGMA query_only=ON;").unwrap();
    let owner = owner(&store);
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let mut cursor = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut cursor).unwrap();
    let retained =
        retain_selected_max(&store, &owner, batch.max_slot(13).unwrap().unwrap()).unwrap();
    assert_eq!(
        retained.read_personal_cursor(9).unwrap().as_deref(),
        Some("100")
    );
    assert_eq!(
        retained.read_personal_cursor(10).unwrap().as_deref(),
        Some("")
    );
    assert_eq!(retained.read_personal_cursor(11).unwrap(), None);
    store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE provider_accounts SET can_read=0 WHERE user_id='fictional-owner' AND id='max:77'; PRAGMA query_only=ON;").unwrap();
    assert!(retained.read_personal_cursor(9).is_err());
}

#[test]
fn modern_gmail_slot_retains_exact_owner_mailbox_and_cursor() {
    use super::super::configured_gmail_connected_source::retain_selected_gmail;
    use sha2::{Digest, Sha256};
    let store = fixture();
    let foreign_store = fixture();
    let account = format!(
        "email:{}",
        &format!(
            "{:x}",
            Sha256::digest(b"fictional-owner\0imap.gmail.com\0fixture@gmail.invalid")
        )[..28]
    );
    for s in [&store, &foreign_store] {
        s.connection
            .execute_batch("PRAGMA query_only=OFF;")
            .unwrap();
        s.connection.execute("INSERT INTO provider_accounts VALUES('fictional-owner',?1,'email','fixture@gmail.invalid',1,1,'connector:aaaaaaaabbbbbbbbcccccccc')",rusqlite::params![account]).unwrap();
        s.connection.execute("INSERT INTO provider_accounts VALUES('other',?1,'email','foreign@gmail.invalid',1,1,'connector:ddddddddeeeeeeeeffffffff')",rusqlite::params![account]).unwrap();
        s.connection
            .execute(
                "INSERT INTO user_preferences VALUES('fictional-owner',?1,'42:21',0)",
                rusqlite::params![format!("source_cursor:{account}")],
            )
            .unwrap();
        s.connection
            .execute(
                "INSERT INTO user_preferences VALUES('other',?1,'99:999',0)",
                rusqlite::params![format!("source_cursor:{account}")],
            )
            .unwrap();
        s.connection.execute_batch("PRAGMA query_only=ON;").unwrap();
    }
    let one = owner(&store);
    let other = owner(&foreign_store);
    let source = one
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let mut cursor = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut cursor).unwrap();
    assert!(batch.email_slot(0).unwrap().is_none());
    assert!(retain_selected_gmail(&store, &one, batch.email_slot(1).unwrap().unwrap()).is_err());
    assert!(retain_selected_gmail(
        &foreign_store,
        &other,
        batch.email_slot(12).unwrap().unwrap()
    )
    .is_err());
    let retained =
        retain_selected_gmail(&store, &one, batch.email_slot(12).unwrap().unwrap()).unwrap();
    assert_eq!(retained.read_cursor().unwrap().as_deref(), Some("42:21"));
    store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE provider_accounts SET credential_ref='connector:ddddddddeeeeeeeeffffffff' WHERE user_id='fictional-owner' AND provider='email' AND id LIKE 'email:%'; PRAGMA query_only=ON;").unwrap();
    assert!(retained.read_cursor().is_err());
}
