
use super::*;
use std::{fs,path::PathBuf,sync::atomic::{AtomicU64,Ordering}};
struct Fixture(PathBuf);impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
#[test]
fn actual_local_create_owner_key_replay_and_collision_refusal(){
    static N:AtomicU64=AtomicU64::new(0);
    let fixture=Fixture(std::env::temp_dir().join(format!("userio-local-create-{}-{}",std::process::id(),N.fetch_add(1,Ordering::Relaxed))));
    fs::create_dir(&fixture.0).unwrap();
    let path=fixture.0.join("fixture.sqlite3");
    let mut writer=Connection::open(&path).unwrap();
    writer.execute_batch("CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_key TEXT,route_id TEXT,source TEXT,sender TEXT,
      identity_id TEXT,response_mode TEXT,updated_at REAL,account_ref TEXT DEFAULT '',peer_id TEXT DEFAULT '',conversation_kind TEXT DEFAULT 'unknown',PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key));
      CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
      CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,sender TEXT);
      CREATE TABLE drafts(user_id TEXT,conversation_id TEXT);
      CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,is_explicit INTEGER);").unwrap();
    let reader=Connection::open_with_flags(&path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let owner=AdmittedOwner::from_admission("a").unwrap();
    let run=|writer:&mut Connection,source:&str,sender:&str,now:f64|{
        let tx=writer.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
        let staged=stage_local_create(&tx,&reader,&owner,source,sender,now)?;
        tx.commit()?;staged.verify_committed(writer,&reader,&owner)
    };
    let id=run(&mut writer,"email","Straße@example.test",1.).unwrap();
    assert_eq!(id,deterministic_local_id("a","email:strasse@example.test"));
    assert_eq!(run(&mut writer,"gmail:fixture","STRASSE@example.test",2.).unwrap(),id);
    assert_eq!(reader.query_row("SELECT updated_at FROM conversations WHERE user_id='a' AND id=?1",[&id],|r|r.get::<_,f64>(0)).unwrap(),1.);
    let collision=deterministic_local_id("a","sms:collision");
    writer.execute("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,response_mode,updated_at) VALUES('a',?1,'other-key','sms','sms','other','approve',1)",[&collision]).unwrap();
    assert!(matches!(run(&mut writer,"sms","collision",3.),Err(CreateEffectError::Mismatch)));
    assert!(matches!(run(&mut writer,"vk","literal",4.),Err(CreateEffectError::Unsupported)));
    assert_eq!(reader.query_row("SELECT COUNT(*) FROM conversations",[],|r|r.get::<_,i64>(0)).unwrap(),2);
}
