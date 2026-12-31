
use super::*;
use std::{fs,path::PathBuf,sync::atomic::{AtomicU64,Ordering}};
struct Fixture(PathBuf);impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
#[test]
fn actual_cached_triage_committed_readback_no_new_classifier(){
    static N:AtomicU64=AtomicU64::new(0);
    let fixture=Fixture(std::env::temp_dir().join(format!("userio-secretary-triage-{}-{}",std::process::id(),N.fetch_add(1,Ordering::Relaxed))));
    fs::create_dir(&fixture.0).unwrap();
    let path=fixture.0.join("fixture.sqlite3");
    let mut writer=Connection::open(&path).unwrap();
    writer.execute_batch(r#"CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
      CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT);
      CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
      CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,body TEXT,received_at REAL,direction TEXT,deleted_at REAL);
      CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER);
      CREATE TABLE workspace_triage(user_id TEXT,event_seq INTEGER,request_id TEXT,status TEXT,attempts INTEGER,send_state TEXT,result_json TEXT,draft_ids_json TEXT,last_error TEXT,selected_draft_id TEXT,send_receipt TEXT,feedback_label TEXT,feedback_actor TEXT,feedback_at REAL,PRIMARY KEY(user_id,event_seq));
      CREATE TABLE conversation_secretary_jobs(user_id TEXT,job_id TEXT,conversation_id TEXT,event_seq INTEGER,triage_request_id TEXT,actor TEXT,source TEXT,account_ref TEXT,peer_id TEXT,message_id TEXT,attempt INTEGER,status TEXT,created_at REAL,updated_at REAL,parent_job_id TEXT,session_id TEXT,session_url TEXT,result_text TEXT,last_error TEXT,worker_id TEXT);
      CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,summary TEXT,through_message_rowid INTEGER,through_message_id TEXT,summarized_message_count INTEGER,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE drafts(user_id TEXT,id TEXT,body TEXT,status TEXT,outbox_receipt TEXT);
      INSERT INTO conversations VALUES('a','chat','telegram','account','peer','direct'),('b','chat','telegram','foreign','peer','direct');
      INSERT INTO messages VALUES('a','telegram','m','chat','inbound',1,'incoming',NULL);
      INSERT INTO workspace_events VALUES(1,'a','telegram','m','chat',1,0);
      INSERT INTO workspace_triage(user_id,event_seq,request_id,status,attempts,send_state,result_json,draft_ids_json)
        VALUES('a',1,'req','completed',1,'none','{"importance":0.84}','[]');
      INSERT INTO user_preferences VALUES('a','summary_retention_days','0',1);
      INSERT INTO conversation_summaries VALUES('a','chat',' Persisted summary ',1,'m',1,1),('b','chat','foreign',1,'m',1,1);"#).unwrap();
    let reader=Connection::open_with_flags(&path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let owner=AdmittedOwner::from_admission("a").unwrap();
    let run=|writer:&mut Connection,now:f64|{
        let tx=writer.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
        let staged=stage_cached_triage(&tx,&reader,&owner,"chat","userio-web:owner",now)?;
        tx.commit()?;staged.verify_committed(writer,&reader,&owner)
    };
    let result=run(&mut writer,2.).unwrap();
    assert_eq!(result["triage"]["triage"]["importance"],0.84);
    assert_eq!(result["summary"],"Persisted summary");
    assert_eq!(result["actor"],"userio-web:owner");
    assert_eq!(reader.query_row("SELECT summary FROM conversation_summaries WHERE user_id='b'",[],|r|r.get::<_,String>(0)).unwrap(),"foreign");
    assert_eq!(reader.query_row("SELECT attempts FROM workspace_triage WHERE user_id='a'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    writer.execute("DELETE FROM conversation_summaries WHERE user_id='a'",[]).unwrap();
    assert!(matches!(run(&mut writer,3.),Err(CachedTriageError::ModelUnavailable)));
    writer.execute("UPDATE workspace_triage SET status='failed' WHERE user_id='a'",[]).unwrap();
    assert!(matches!(run(&mut writer,4.),Err(CachedTriageError::ModelUnavailable)));
}
