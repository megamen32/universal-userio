    use super::*;
    #[test]
    fn child_claim() {
        let Ok(path)=std::env::var("CLAIM_TEST_DB") else { return };
        let mut db=rusqlite::Connection::open(path).unwrap();
        let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
        let result=claim(tx,"user","account","fresh","digest").unwrap();
        if std::env::var("CLAIM_TEST_FIRST").is_ok() {
            assert_eq!(result,None);
            std::fs::write(std::env::var("CLAIM_TEST_READY").unwrap(),b"ready").unwrap();
            while !std::path::Path::new(&std::env::var("CLAIM_TEST_RELEASE").unwrap()).exists() { std::thread::sleep(std::time::Duration::from_millis(10)); }
            std::fs::write(std::env::var("CLAIM_TEST_EFFECT").unwrap(),b"one").unwrap();
            db.execute("UPDATE claims SET receipt='receipt' WHERE request='fresh'",[]).unwrap();
        } else { assert_eq!(result,Some(None)); }
    }
    #[test]
    fn typing_http_exact_claim_and_one_provider_effect() {
        let dir=tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let path=dir.path().join("store.sqlite");
        let db=rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE conversations(user_id TEXT,id TEXT,account_ref TEXT,source TEXT,peer_id TEXT);
            CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,can_reply INTEGER,enabled INTEGER);
            CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,deleted_at TEXT,provider_thread_id TEXT,provider_reply_to TEXT);
            CREATE TABLE messenger_actions(user_id TEXT,id TEXT,request_id TEXT,envelope TEXT,status TEXT);
            INSERT INTO conversations VALUES('u','room','telegram:123','telegram','12');
            INSERT INTO provider_accounts VALUES('u','telegram:123','telegram',1,1,1);
            INSERT INTO messages VALUES('u','room','telegram','telegram:123|12:77',NULL,'70',NULL);").unwrap();
        let config=Config {user:"u".into(),account:"telegram:123".into(),db:path.to_string_lossy().into_owned(),token_file:String::new()};
        let journal=dir.path().join("reaction-claims.sqlite");
        let make=|id:&str,status:&str|{
            let action_id=format!("action_{}",crate::native::hash(format!("u\0{id}").as_bytes()));
            let envelope=json!({"schema":"userio.messenger.v1","action":"typing","channel":"telegram",
                "user_id":"u","account_ref":"telegram:123","request_id":id,"action_id":action_id,
                "conversation_id":"room","peer_id":"12","source_message_id":"telegram:123|12:77",
                "source_provider_message_id":"77","thread_id":"70","payload":{"active":true}});
            db.execute("INSERT INTO messenger_actions VALUES(?,?,?,?,?)",
                rusqlite::params!["u",action_id,id,envelope.to_string(),status]).unwrap();
            envelope
        };
        let id="typing-fixture-001";
        let envelope=make(id,"sending");
        let proof=json!({"account_ref":"telegram:123","peer_id":"12","receipt":{"ok":true,"account_id":"telegram:123",
            "peer_id":"12","thread_id":"70","active":true,"provider_read_acknowledged":false}});
        let first=typing_dispatch(&config,id,&envelope,&journal,||Ok(proof.clone()));
        assert_eq!(first["effect"],"accepted");
        assert_eq!(first["result"],proof);
        assert_eq!(typing_dispatch(&config,id,&envelope,&journal,||panic!("repeat")),first);
        db.execute("UPDATE messenger_actions SET status='accepted' WHERE request_id=?",[id]).unwrap();
        assert_eq!(typing_dispatch(&config,id,&envelope,&journal,||panic!("accepted replay")),first);
        let mut altered=envelope.clone();altered["payload"]["active"]=json!(false);
        assert_eq!(typing_dispatch(&config,id,&altered,&journal,||panic!("altered intent"))["error"]["effect"],"none");
        let lost="typing-fixture-lost";
        let lost_envelope=make(lost,"sending");
        assert_eq!(typing_dispatch(&config,lost,&lost_envelope,&journal,||Err("unknown"))["error"]["code"],"unknown");
        assert_eq!(typing_dispatch(&config,lost,&lost_envelope,&journal,||panic!("lost replay"))["error"]["code"],"unknown");
        let refused="typing-fixture-refused";
        let refused_envelope=make(refused,"sending");
        assert_eq!(typing_dispatch(&config,refused,&refused_envelope,&journal,||Err("forbidden"))["error"]["effect"],"none");
        assert_eq!(typing_dispatch(&config,refused,&refused_envelope,&journal,||Ok(proof))["effect"],"accepted");
        let unclaimed=make("typing-fixture-proposed","proposed");
        assert_eq!(typing_dispatch(&config,"typing-fixture-proposed",&unclaimed,&journal,||panic!("unclaimed"))["error"]["effect"],"none");
    }
    #[test]
    fn only_an_unanswered_claim_is_released() {
        let mut db=rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE claims(user TEXT,account TEXT,request TEXT,intent TEXT,receipt TEXT,PRIMARY KEY(user,account,request));").unwrap();
        let take=|db:&mut rusqlite::Connection| claim(db.transaction().unwrap(),"user","account","key","digest").unwrap();
        assert_eq!(take(&mut db),None);
        release(&db,"user","account","key","digest").unwrap();
        assert_eq!(take(&mut db),None);
        db.execute("UPDATE claims SET receipt='7'",[]).unwrap();
        release(&db,"user","account","key","digest").unwrap();
        assert_eq!(take(&mut db),Some(Some("7".into())));
    }
    #[test]
    fn independent_process_claim_contention() {
        let dir=tempfile::tempdir().unwrap(); let root=dir.path();
        let dbpath=root.join("journal"); let ready=root.join("ready"); let release=root.join("release"); let effect=root.join("effect");
        let db=rusqlite::Connection::open(&dbpath).unwrap();
        db.execute_batch("CREATE TABLE claims(user TEXT,account TEXT,request TEXT,intent TEXT,receipt TEXT,PRIMARY KEY(user,account,request));").unwrap(); drop(db);
        let spawn=|first:bool| { let mut cmd=std::process::Command::new(std::env::current_exe().unwrap()); cmd.args(["--exact","server::claim_tests::child_claim","--nocapture"]).env("CLAIM_TEST_DB",&dbpath).env("CLAIM_TEST_READY",&ready).env("CLAIM_TEST_RELEASE",&release).env("CLAIM_TEST_EFFECT",&effect); if first { cmd.env("CLAIM_TEST_FIRST","1"); } cmd.spawn().unwrap() };
        let mut first=spawn(true);
        for _ in 0..500 { if ready.exists() { break } std::thread::sleep(std::time::Duration::from_millis(10)); }
        assert!(ready.exists()); assert!(!effect.exists());
        assert!(spawn(false).wait().unwrap().success()); assert!(!effect.exists());
        std::fs::write(release,b"go").unwrap(); assert!(first.wait().unwrap().success());
        assert_eq!(std::fs::read(effect).unwrap(),b"one");
        let mut db=rusqlite::Connection::open(dbpath).unwrap(); let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
        assert_eq!(claim(tx,"user","account","fresh","digest").unwrap(),Some(Some("receipt".into())));
    }
    #[test]
    fn killed_after_claim_stays_pending() {
        let dir=tempfile::tempdir().unwrap(); let root=dir.path();
        let dbpath=root.join("journal"); let ready=root.join("ready"); let release=root.join("release"); let effect=root.join("effect");
        let db=rusqlite::Connection::open(&dbpath).unwrap();
        db.execute_batch("CREATE TABLE claims(user TEXT,account TEXT,request TEXT,intent TEXT,receipt TEXT,PRIMARY KEY(user,account,request));").unwrap(); drop(db);
        let spawn=|first:bool| { let mut cmd=std::process::Command::new(std::env::current_exe().unwrap()); cmd.args(["--exact","server::claim_tests::child_claim","--nocapture"]).env("CLAIM_TEST_DB",&dbpath).env("CLAIM_TEST_READY",&ready).env("CLAIM_TEST_RELEASE",&release).env("CLAIM_TEST_EFFECT",&effect); if first { cmd.env("CLAIM_TEST_FIRST","1"); } cmd.spawn().unwrap() };
        let mut first=spawn(true);
        for _ in 0..500 { if ready.exists() { break } std::thread::sleep(std::time::Duration::from_millis(10)); }
        assert!(ready.exists()); first.kill().unwrap(); assert!(!first.wait().unwrap().success());
        assert!(spawn(false).wait().unwrap().success()); assert!(!effect.exists());
    }
