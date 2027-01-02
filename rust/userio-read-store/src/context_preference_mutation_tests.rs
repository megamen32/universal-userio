
use super::*;
use std::{fs,path::PathBuf,sync::atomic::{AtomicU64,Ordering}};
struct Fixture(PathBuf);impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
#[test]
fn actual_context_preferences_commit_and_owner_only_summary_policy(){
    static N:AtomicU64=AtomicU64::new(0);
    let fixture=Fixture(std::env::temp_dir().join(format!("userio-context-pref-{}-{}",std::process::id(),N.fetch_add(1,Ordering::Relaxed))));
    fs::create_dir(&fixture.0).unwrap();
    let path=fixture.0.join("fixture.sqlite3");
    let mut writer=Connection::open(&path).unwrap();
    writer.execute_batch("CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
      CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
      CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,summary TEXT,updated_at REAL,through_message_rowid INTEGER,through_message_id TEXT,summarized_message_count INTEGER,PRIMARY KEY(user_id,conversation_id));
      INSERT INTO conversations VALUES('a','keep','telegram','direct'),('a','drop','gmail','direct'),('b','drop','gmail','direct');
      INSERT INTO conversation_summaries VALUES('a','keep',' keep ',10,1,'m',1),('a','drop','drop',10,1,'m',1),('b','drop','foreign',10,1,'m',1);
      INSERT INTO user_preferences VALUES('b','context_message_count','9',10);").unwrap();
    let reader=Connection::open_with_flags(&path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let owner=AdmittedOwner::from_admission("a").unwrap();
    let run=|writer:&mut Connection,raw:&[u8],now:f64|{
        let tx=writer.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
        let staged=stage_context_preferences(&tx,&reader,&owner,raw,now)?;
        tx.commit()?;staged.verify_committed(writer,&reader,&owner)
    };
    let changed=run(&mut writer,br#"{"message_count":5,"max_message_count":150,"summary_retention_days":0,"summary_token_budget":64,"cache_channels":{"telegram":true,"email:chosen":true,"gmail":false}}"#,20.).unwrap();
    assert_eq!(changed["message_count"],5);
    assert_eq!(changed["cache_channels"]["gmail"],false);
    assert_eq!(reader.query_row("SELECT summary FROM conversation_summaries WHERE user_id='a' AND conversation_id='keep'",[],|r|r.get::<_,String>(0)).unwrap(),"keep");
    assert_eq!(reader.query_row("SELECT COUNT(*) FROM conversation_summaries WHERE user_id='a' AND conversation_id='drop'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(reader.query_row("SELECT summary FROM conversation_summaries WHERE user_id='b' AND conversation_id='drop'",[],|r|r.get::<_,String>(0)).unwrap(),"foreign");
    assert!(matches!(run(&mut writer,br#"{"message_count":true}"#,21.),Err(ContextMutationError::Invalid(_))));
    assert!(matches!(run(&mut writer,br#"{"max_message_count":4}"#,22.),Err(ContextMutationError::Invalid(_))));
    assert_eq!(read_owner_context_policy(&reader,&owner).unwrap(),changed);
}
