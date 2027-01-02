use super::*;
use rusqlite::{params, Connection};

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/conversation_account_pin.sql"
    ))
    .unwrap();
    db
}

fn account(db: &Connection, user: &str, id: &str) -> String {
    db.query_row(
        "SELECT account_ref FROM conversations WHERE user_id=?1 AND id=?2",
        params![user, id],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn same_owner_alias_pin_is_idempotent_and_protects_pending_draft_and_phone() {
    let mut db = fixture();
    let a = AdmittedOwner::from_admission("owner-a").unwrap();
    let b = AdmittedOwner::from_admission("owner-b").unwrap();
    for (owner, id, requested, expected) in [
        (&a, "old", " account-new ", true),
        (&a, "pending", "account-new", false),
        (&a, "pending", "account-old", true),
        (&a, "sending", "account-new", false),
        (&a, "unknown", "account-new", false),
        (&a, "approved", "account-new", true),
        (&a, "locked-phone", "account-new", false),
        (&a, "locked-phone", "account-old", true),
        (&a, "other-phone", "\u{001c}account-new\u{001f}", true),
        (&a, "missing-alias", "account-new", false),
        (&a, "foreign-alias", "account-new", false),
        (&a, "foreign-only", "account-new", false),
        (&a, "same-id", "", true),
        (&b, "old", "foreign-new", true),
    ] {
        assert_eq!(
            pin_account(&mut db, owner, id, requested).unwrap(),
            expected,
            "unexpected result for {id}"
        );
    }
    assert_eq!(account(&db, "owner-a", "normal"), "account-new");
    assert_eq!(account(&db, "owner-a", "hop-two"), "account-second");
    assert_eq!(account(&db, "owner-a", "locked-phone"), "account-old");
    assert_eq!(account(&db, "owner-a", "other-phone"), "account-new");
    assert_eq!(account(&db, "owner-a", "same-id"), "");
    assert_eq!(account(&db, "owner-b", "normal"), "foreign-account");
    assert_eq!(account(&db, "owner-b", "foreign-only"), "foreign-new");
}

#[test]
fn pin_refuses_readonly_and_unexpected_readback_without_partial_change() {
    let mut db = fixture();
    let a = AdmittedOwner::from_admission("owner-a").unwrap();
    db.execute_batch(
        "CREATE TRIGGER sabotage_pin AFTER UPDATE ON conversations
         WHEN NEW.user_id='owner-a' AND NEW.id='normal'
         BEGIN UPDATE conversations SET account_ref='wrong' WHERE user_id=NEW.user_id AND id=NEW.id; END;",
    ).unwrap();
    assert!(pin_account(&mut db, &a, "old", "account-new").is_err());
    assert_eq!(account(&db, "owner-a", "normal"), "account-old");
    db.execute_batch("DROP TRIGGER sabotage_pin; PRAGMA query_only=ON;")
        .unwrap();
    assert!(pin_account(&mut db, &a, "old", "account-new").is_err());
    assert_eq!(account(&db, "owner-a", "normal"), "account-old");
}


#[test]
fn actual_retained_account_pin_committed_alias_receipt_and_pending_refusal(){
    use std::{fs,path::PathBuf,sync::atomic::{AtomicU64,Ordering}};
    struct Fixture(PathBuf);impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
    static N:AtomicU64=AtomicU64::new(0);
    let fixture=Fixture(std::env::temp_dir().join(format!("userio-pin-{}-{}",std::process::id(),N.fetch_add(1,Ordering::Relaxed))));
    fs::create_dir(&fixture.0).unwrap();
    let path=fixture.0.join("fixture.sqlite3");
    let mut writer=Connection::open(&path).unwrap();
    writer.execute_batch(include_str!("../tests/fixtures/conversation_account_pin.sql")).unwrap();
    let reader=Connection::open_with_flags(&path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let owner=AdmittedOwner::from_admission("owner-a").unwrap();
    for(id,requested,expected)in [("old","account-new",true),("pending","account-new",false),("pending","account-old",true),("locked-phone","account-new",false),("foreign-only","account-new",false)]{
        let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
        let staged=stage_account_pin(&tx,&reader,&owner,id,requested).unwrap();
        tx.commit().unwrap();
        assert_eq!(staged.verify_committed(&writer,&reader,&owner).unwrap(),expected);
    }
    assert_eq!(account(&reader,"owner-a","normal"),"account-new");
    assert_eq!(account(&reader,"owner-a","hop-two"),"account-second");
    assert_eq!(account(&reader,"owner-b","normal"),"foreign-account");
}
