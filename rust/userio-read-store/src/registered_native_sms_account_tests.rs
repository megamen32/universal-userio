use super::*;
use rusqlite::Connection;

fn row(id: &str) -> PublicAccountRow {
    PublicAccountRow {
        id: id.into(),
        provider: "sms".into(),
        display_name: "fixture".into(),
        can_read: true,
        can_reply: false,
        enabled: true,
    }
}
fn store() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,can_reply INTEGER,enabled INTEGER,credential_ref TEXT)").unwrap();
    ReadStore { connection }
}
fn put(s: &ReadStore, owner: &str, id: &str, enabled: i64, category: &str) {
    s.connection
        .execute(
            "INSERT INTO provider_accounts VALUES (?1,?2,'sms','fixture',1,0,?3,?4)",
            params![owner, id, enabled, category],
        )
        .unwrap();
}
fn freeze(s: &ReadStore) {
    s.connection.execute_batch("PRAGMA query_only=ON").unwrap();
}
#[test]
fn selects_exact_unique_read_native_category_only_same_owner_and_store() {
    let s = store();
    put(&s, "fictional", "a-apk", 1, "sms-agent:fixture");
    put(&s, "fictional", "b-native", 1, "sms-native:default");
    put(&s, "fictional", "c-native", 1, "sms-native:default");
    s.connection.execute("UPDATE provider_accounts SET can_read=0 WHERE id='c-native'",[]).unwrap();
    put(&s, "other", "a-native", 1, "sms-native:default");
    freeze(&s);
    let owner = AdmittedOwner::from_admission("fictional").unwrap();
    let other = AdmittedOwner::from_admission("other").unwrap();
    let selected = row("b-native");
    let r = s
        .observe_registered_native_sms_account(&owner, &selected)
        .unwrap();
    assert_eq!(r.recheck_same_registration(&s, &owner, &selected), Ok(()));
    assert!(r.recheck_same_registration(&s, &other, &selected).is_err());
    assert!(s
        .observe_registered_native_sms_account(&owner, &row("c-native"))
        .is_err());
    let other_store = store();
    put(
        &other_store,
        "fictional",
        "b-native",
        1,
        "sms-native:default",
    );
    freeze(&other_store);
    assert!(r
        .recheck_same_registration(&other_store, &owner, &selected)
        .is_err());
}
#[test]
fn rejects_writable_wrong_category_read_disabled_and_duplicate() {
    let s = store();
    let owner = AdmittedOwner::from_admission("fictional").unwrap();
    put(&s, "fictional", "native", 1, "sms-native:default");
    assert!(matches!(
        s.observe_registered_native_sms_account(&owner, &row("native")),
        Err(RegisteredNativeSmsError::ReadOnlyRequired)
    ));
    put(&s, "fictional", "native", 1, "sms-native:default");
    freeze(&s);
    assert!(matches!(
        s.observe_registered_native_sms_account(&owner, &row("native")),
        Err(RegisteredNativeSmsError::AmbiguousAccount)
    ));
    let mut no_read = row("native");
    no_read.can_read = false;
    assert!(s
        .observe_registered_native_sms_account(&owner, &no_read)
        .is_err());
    let wrong = store();
    put(&wrong, "fictional", "native", 1, "sms-native:other");
    freeze(&wrong);
    assert!(wrong
        .observe_registered_native_sms_account(&owner, &row("native"))
        .is_err());
}

#[test]
fn rejects_distinct_ambiguous_readable_native_accounts(){
    let s=store();
    put(&s,"fictional","a-native",1,"sms-native:default");
    put(&s,"fictional","b-native",1,"sms-native:default");
    freeze(&s);
    let owner=AdmittedOwner::from_admission("fictional").unwrap();
    assert!(matches!(s.observe_registered_native_sms_account(&owner,&row("a-native")),Err(RegisteredNativeSmsError::AmbiguousAccount)));
}
