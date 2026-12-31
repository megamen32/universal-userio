use super::*;
use crate::configured_auth_match::configured_service_match;
use rusqlite::Connection;
fn store(extra: &str) -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT,created_at REAL);
        CREATE TABLE settings(key TEXT,value TEXT);
        CREATE TABLE legacy_default_account_enrollments(user_id TEXT,provider TEXT);
        CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,can_reply INTEGER,enabled INTEGER,credential_ref TEXT);
        INSERT INTO users VALUES('fictional-owner','fixture-display','owner',1);
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    connection.execute_batch(extra).unwrap();
    connection.execute_batch("PRAGMA query_only=ON").unwrap();
    ReadStore { connection }
}
fn verified(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    let token = "fictional-sms-fixture";
    let receipt = configured_service_match(&format!("Bearer {token}"), token)
        .unwrap()
        .unwrap();
    store.observe_configured_owner(receipt).unwrap()
}
const EXACT:&str="INSERT INTO legacy_default_account_enrollments VALUES('fictional-owner','sms');
    INSERT INTO provider_accounts VALUES('fictional-owner','sms','sms',1,1,1,'sms-native:default');";
#[test]
fn actual_existing_default_and_explicit_matching_owner_only() {
    let s = store(EXACT);
    let owner = verified(&s);
    assert!(owner
        .observe_selected_sms_default(&s, LegacyOwnerSelection::Default)
        .is_ok());
    assert!(owner
        .observe_selected_sms_default(
            &s,
            selected_legacy_owner(Some(" fictional-owner ".into())).unwrap()
        )
        .is_ok());
    assert!(matches!(
        owner.observe_selected_sms_default(&s, LegacyOwnerSelection::Explicit("other".into())),
        Err(SmsEnrollmentObservationError::OwnerMismatch)
    ));
    assert!(selected_legacy_owner(Some(" ".into())).is_err());
    let other = store(EXACT);
    assert!(owner
        .observe_selected_sms_default(&other, LegacyOwnerSelection::Default)
        .is_err());
}
#[test]
fn considered_only_missing_disabled_foreign_and_ambiguous_refuse() {
    for sql in [
        "INSERT INTO legacy_default_account_enrollments VALUES('fictional-owner','sms');",
        "INSERT INTO provider_accounts VALUES('fictional-owner','sms','sms',1,1,1,'sms-native:default');",
        "INSERT INTO legacy_default_account_enrollments VALUES('fictional-owner','sms'); INSERT INTO provider_accounts VALUES('other','sms','sms',1,1,1,'sms-native:default');",
        "INSERT INTO legacy_default_account_enrollments VALUES('fictional-owner','sms'); INSERT INTO provider_accounts VALUES('fictional-owner','sms','sms',1,1,0,'sms-native:default');",
        "INSERT INTO legacy_default_account_enrollments VALUES('fictional-owner','sms'),('fictional-owner','sms'); INSERT INTO provider_accounts VALUES('fictional-owner','sms','sms',1,1,1,'sms-native:default');",
    ] { let s=store(sql); assert!(verified(&s).observe_selected_sms_default(&s,LegacyOwnerSelection::Default).is_err()); }
    let s = store(&format!(
        "{EXACT} INSERT INTO users VALUES('earlier','other','owner',0);"
    ));
    let owner = verified(&s);
    assert!(owner
        .observe_selected_sms_default(&s, LegacyOwnerSelection::Default)
        .is_err());
    assert!(owner
        .observe_selected_sms_default(&s, LegacyOwnerSelection::Explicit("fictional-owner".into()))
        .is_ok());
}
