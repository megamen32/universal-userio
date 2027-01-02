
use super::*;
use std::{fs,path::PathBuf,sync::atomic::{AtomicU64,Ordering}};
struct Fixture(PathBuf);impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
#[test]
fn actual_owner_public_ai_metadata_reset_committed_receipt(){
    static N:AtomicU64=AtomicU64::new(0);
    let fixture=Fixture(std::env::temp_dir().join(format!("userio-ai-public-{}-{}",std::process::id(),N.fetch_add(1,Ordering::Relaxed))));
    fs::create_dir(&fixture.0).unwrap();
    let path=fixture.0.join("fixture.sqlite3");
    let mut writer=Connection::open(&path).unwrap();
    // The test deliberately omits the private column; actual metadata/reset
    // must not need its value. Existing legacy table has that column.
    writer.execute_batch("CREATE TABLE user_ai_settings(user_id TEXT PRIMARY KEY,endpoint TEXT,model TEXT,updated_at REAL);
        INSERT INTO user_ai_settings VALUES('a','https://fixture.example','fixture-model',1),('b','https://foreign.example','foreign-model',1);").unwrap();
    let reader=Connection::open_with_flags(&path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let owner=AdmittedOwner::from_admission("a").unwrap();
    let foreign=AdmittedOwner::from_admission("b").unwrap();
    assert_eq!(public_settings(&reader,&owner).unwrap(),json!({"endpoint":"https://fixture.example","model":"fixture-model","has_key":true}));
    for expected in [true,false]{
        let tx=writer.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
        let staged=stage_reset(&tx,&reader,&owner).unwrap();tx.commit().unwrap();
        assert_eq!(staged.verify_committed(&writer,&reader,&owner).unwrap(),expected);
    }
    assert_eq!(public_settings(&reader,&owner).unwrap(),json!({"endpoint":"","model":"","has_key":false}));
    assert_eq!(public_settings(&reader,&foreign).unwrap(),json!({"endpoint":"https://foreign.example","model":"foreign-model","has_key":true}));
}
