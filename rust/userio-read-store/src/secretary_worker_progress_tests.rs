
use super::*;
use std::{fs,path::PathBuf,sync::atomic::{AtomicU64,Ordering}};
struct Fixture(PathBuf);impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}

#[test]
fn actual_worker_result_claim_cas_and_immutable_receipt() {
    static N:AtomicU64=AtomicU64::new(0);
    let fixture=Fixture(std::env::temp_dir().join(format!("userio-secretary-progress-{}-{}",std::process::id(),N.fetch_add(1,Ordering::Relaxed))));
    fs::create_dir(&fixture.0).unwrap();
    let path=fixture.0.join("fixture.sqlite3");
    let mut writer=Connection::open(&path).unwrap();
    writer.execute_batch(r#"CREATE TABLE conversation_secretary_jobs(user_id TEXT,job_id TEXT,conversation_id TEXT,event_seq INTEGER,triage_request_id TEXT,actor TEXT,source TEXT,account_ref TEXT,peer_id TEXT,message_id TEXT,attempt INTEGER,status TEXT,created_at REAL,updated_at REAL,parent_job_id TEXT,session_id TEXT,session_url TEXT,result_text TEXT,last_error TEXT,worker_id TEXT,PRIMARY KEY(user_id,job_id));
      INSERT INTO conversation_secretary_jobs(user_id,job_id,conversation_id,event_seq,triage_request_id,actor,source,account_ref,peer_id,message_id,attempt,status,created_at,updated_at)
      VALUES('owner','secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','chat',1,'request','owner','telegram','account','peer','message',1,'accepted',1,1),
      ('foreign','secretary-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb','other',2,'request','foreign','telegram','foreign-account','foreign-peer','message',1,'accepted',1,1);"#).unwrap();
    let reader=Connection::open_with_flags(&path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let owner=AdmittedOwner::from_admission("owner").unwrap();
    let id="secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let run=|writer:&mut Connection,id:&str,value:Value,now:f64|{
        let tx=writer.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
        let staged=stage_progress(&tx,&reader,&owner,id,&value,now)?;
        tx.commit()?;staged.verify_committed(writer,&reader,&owner)
    };
    let valid_url="https://agent.bezrabotnyi.com/#/session/fast-agent%3Aanalysis";
    let running=json!({"phase":"running","worker_id":"w1","session_id":"fast-agent:analysis","session_url":valid_url});
    assert!(matches!(run(&mut writer,id,running.clone(),2.),Err(ProgressError::Invalid("secretary job must be claimed before progress"))));
    assert!(matches!(run(&mut writer,"secretary-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",json!({"phase":"accepted","worker_id":"w1"}),2.),Err(ProgressError::Missing)));
    let accepted=run(&mut writer,id,json!({"phase":"accepted","worker_id":"w1"}),2.).unwrap();
    assert_eq!(accepted["job"]["worker_id"],"w1");
    assert!(matches!(run(&mut writer,id,json!({"phase":"accepted","worker_id":"w2"}),3.),Err(ProgressError::Invalid("secretary job worker binding is immutable"))));
    for url in ["http://agent.bezrabotnyi.com/#/session/key","https://agent.bezrabotnyi.com.evil/#/session/key","https://agent.bezrabotnyi.com/#/session/a/b","https://agent.bezrabotnyi.com/#/session/%xx"]{
        assert!(matches!(run(&mut writer,id,json!({"phase":"running","worker_id":"w1","session_id":"s","session_url":url}),3.),Err(ProgressError::Invalid("invalid Agent Herder session URL"))));
    }
    let started=run(&mut writer,id,running,3.).unwrap();assert_eq!(started["job"]["status"],"running");
    let completed=run(&mut writer,id,json!({"phase":"completed","worker_id":"w1","result":"Result supplied by fixture worker"}),4.).unwrap();
    assert_eq!(completed["job"]["result"],"Result supplied by fixture worker");
    assert_eq!(completed["job"]["session_url"],valid_url);
    let replay=run(&mut writer,id,json!({"phase":"completed","worker_id":"w1"}),5.).unwrap();
    assert_eq!(replay["job"]["result"],completed["job"]["result"]);
    let before=raw(&reader,"owner",id).unwrap();
    assert!(matches!(run(&mut writer,id,json!({"phase":"completed","worker_id":"w1","result":"other result"}),6.),Err(ProgressError::Invalid("secretary job result is immutable"))));
    assert!(matches!(run(&mut writer,id,json!({"phase":"failed","worker_id":"w1","error":"late"}),6.),Err(ProgressError::Invalid("secretary job phase regression"))));
    assert_eq!(raw(&reader,"owner",id).unwrap(),before);
}
