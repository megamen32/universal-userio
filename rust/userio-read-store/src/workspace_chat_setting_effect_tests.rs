    use super::*;
    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!(
            "../fixtures/workspace_chat_setting_effect.sql"
        ))
        .unwrap();
        db
    }
    fn obs<'a>(
        requested: &'a str,
        canonical: &'a str,
        source: &'a str,
        default: bool,
        revision: i64,
    ) -> ObservedChat<'a> {
        ObservedChat {
            owner_id: "a",
            send_gate: Some(true),
            requested_id: requested,
            canonical_id: canonical,
            terminal_alias_verified: true,
            source,
            default_enabled: Some(default),
            revision: Some(revision),
        }
    }
    #[test]
    fn actual_web_policy_without_read_send_retires_and_never_resurrects(){
        use std::{fs,path::PathBuf,sync::atomic::{AtomicU64,Ordering}};
        struct Fixture(PathBuf);impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
        static N:AtomicU64=AtomicU64::new(0);
        let fixture=Fixture(std::env::temp_dir().join(format!("userio-web-analysis-policy-{}-{}",std::process::id(),N.fetch_add(1,Ordering::Relaxed))));
        fs::create_dir(&fixture.0).unwrap();
        let path=fixture.0.join("fixture.sqlite3");
        let mut writer=Connection::open(&path).unwrap();
        writer.execute_batch(include_str!("../fixtures/workspace_chat_setting_effect.sql")).unwrap();
        writer.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='a' AND key='capability:send';
          INSERT INTO user_preferences VALUES('a','capability:read','0',1)").unwrap();
        let reader=Connection::open_with_flags(&path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let owner=AdmittedOwner::from_admission("a").unwrap();
        let run=|writer:&mut Connection,enabled:bool,now:f64|{
            let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
            let staged=stage_web_analysis_policy(&tx,&reader,&owner,"alias",enabled,now)?;
            tx.commit()?;staged.verify_committed(writer,&reader,&owner)
        };
        let denied=run(&mut writer,false,10.).unwrap();
        assert_eq!(denied["analysis_policy"]["allowed"],false);
        assert_eq!(denied["analysis_policy"]["policy_revision"],1);
        let allowed=run(&mut writer,true,11.).unwrap();
        assert_eq!(allowed["analysis_policy"]["action"],"allow");
        assert_eq!(allowed["analysis_policy"]["allowed"],false); // account AI preference still denies
        assert_eq!(allowed["analysis_policy"]["policy_revision"],2);
        let retired:i64=reader.query_row("SELECT COALESCE(SUM(eligible),0) FROM workspace_events WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get(0)).unwrap();
        assert_eq!(retired,0);
        let foreign:i64=reader.query_row("SELECT eligible FROM workspace_events WHERE user_id='b' AND conversation_id='chat'",[],|r|r.get(0)).unwrap();
        assert_eq!(foreign,1);
        let direct:i64=reader.query_row("SELECT eligible FROM workspace_events WHERE user_id='a' AND conversation_id='direct'",[],|r|r.get(0)).unwrap();
        assert_eq!(direct,1);
    }
    #[test]
    fn actual_primary_chat_rule_uses_stored_owner_and_revision_readback() {
        let setup = || {
            let db = fixture();
            db.execute_batch("CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
                INSERT INTO users VALUES('a','fixture','owner'),('b','foreign','user');
                CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
                INSERT INTO conversations VALUES('b','foreign-only','phone','account','p','Foreign','group',1);").unwrap();
            for (id, bearer, owner, scope) in [
                ("full", "synthetic-full", "a", "full_access"),
                ("ro", "synthetic-ro", "a", "read_only"),
                ("foreign", "synthetic-foreign", "b", "full_access"),
            ] {
                db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,?2,?3,'personal','access',?4,50)",
                params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
            }
            db
        };
        let read = setup();
        let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
            .unwrap()
            .unwrap();
        let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
            .unwrap()
            .unwrap();
        let ro = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
            .unwrap()
            .unwrap();
        let mut writer = setup();
        let args = json!({"conversation_id":"alias","action":"ignore","reason":"new"});
        assert!(apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-ro",
            &ro,
            &ro,
            &args,
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-foreign",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &json!({"conversation_id":"foreign-only","action":"ignore"}),
            || 10.
        )
        .is_err());
        writer
            .execute_batch(
                "UPDATE user_preferences SET value='0' WHERE user_id='a' AND key='capability:send'",
            )
            .unwrap();
        assert!(apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        writer
            .execute_batch(
                "UPDATE user_preferences SET value='1' WHERE user_id='a' AND key='capability:send'",
            )
            .unwrap();
        let reply = apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 10.,
        )
        .unwrap();
        assert_eq!(reply["chat"]["conversation_id"], "chat");
        assert_eq!(reply["chat"]["policy_revision"], 1);
        assert_eq!(reply["chat"]["action"], "ignore");
        assert_eq!(writer.query_row("SELECT sum(eligible) FROM workspace_events WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(
            writer
                .query_row(
                    "SELECT sum(eligible) FROM workspace_events WHERE user_id='b'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        let reply = apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &json!({"conversation_id":"chat","action":"allow"}),
            || 11.,
        )
        .unwrap();
        assert_eq!(reply["chat"]["policy_revision"], 2);
        assert_eq!(reply["chat"]["allowed"], false);
        writer.execute_batch("CREATE TRIGGER sabotage AFTER UPDATE ON workspace_chat_rules WHEN NEW.user_id='a' BEGIN UPDATE workspace_chat_rules SET reason='wrong' WHERE user_id=NEW.user_id AND conversation_id=NEW.conversation_id; END;").unwrap();
        assert!(apply_primary_stored_chat_setting(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 12.
        )
        .is_err());
        assert_eq!(writer.query_row("SELECT action FROM workspace_chat_rules WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,String>(0)).unwrap(),"allow");
        assert_eq!(
            writer
                .query_row(
                    include_str!("workspace_exclusion_effect_revision.sql"),
                    ["a"],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            "2"
        );
    }

    #[test]
    fn ignore_alias_preserves_exclusion_source_then_allow_stays_disabled() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        let ignored = apply_chat_setting(
            &mut db,
            &owner,
            &obs("alias", "chat", "phone", false, 0),
            &json!({"conversation_id":"alias","action":"ignore","reason":"new"}),
            10.,
            10.,
        )
        .unwrap();
        assert_eq!(ignored["chat"]["action"], "ignore");
        assert_eq!(db.query_row("SELECT source FROM workspace_exclusions WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,String>(0)).unwrap(),"old-source");
        let allowed = apply_chat_setting(
            &mut db,
            &owner,
            &obs("chat", "chat", "phone", false, 1),
            &json!({"conversation_id":"chat","action":"allow"}),
            11.,
            11.,
        )
        .unwrap();
        assert_eq!(allowed["chat"]["allowed"], false);
        assert_eq!(allowed["chat"]["account_ai_disabled"], true);
        assert_eq!(db.query_row("SELECT sum(eligible) FROM workspace_events WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(
            db.query_row(
                "SELECT sum(eligible) FROM workspace_events WHERE user_id='b'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }
    #[test]
    fn inherit_denied_retires_but_direct_default_does_not() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        for (chat, source, default, rev) in
            [("chat", "phone", false, 0), ("direct", "telegram", true, 1)]
        {
            let result = apply_chat_setting(
                &mut db,
                &owner,
                &obs(chat, chat, source, default, rev),
                &json!({"conversation_id":chat,"action":"inherit"}),
                10.,
                10.,
            )
            .unwrap();
            assert_eq!(result["chat"]["allowed"], default);
        }
        assert_eq!(db.query_row("SELECT sum(eligible) FROM workspace_events WHERE user_id='a' AND conversation_id='direct'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }
    #[test]
    fn stale_and_trigger_failure_roll_back() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        let args = json!({"conversation_id":"chat","action":"ignore"});
        assert!(matches!(
            apply_chat_setting(
                &mut db,
                &owner,
                &obs("chat", "chat", "phone", false, 9),
                &args,
                10.,
                10.
            ),
            Err(ChatEffectError::RecordChanged)
        ));
        db.execute_batch("CREATE TRIGGER sabotage BEFORE UPDATE ON workspace_events BEGIN SELECT RAISE(IGNORE); END").unwrap();
        assert!(matches!(
            apply_chat_setting(
                &mut db,
                &owner,
                &obs("chat", "chat", "phone", false, 0),
                &args,
                10.,
                10.
            ),
            Err(ChatEffectError::UnexpectedReadback)
        ));
        assert_eq!(db.query_row("SELECT action FROM workspace_chat_rules WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,String>(0)).unwrap(),"allow");
    }
