use super::staged_wal::*;
use crate::writer_connection_policy::select;
use rusqlite::{Connection, OpenFlags};
use std::{
    fs,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

// Only this child runs the actual file transition, so unrelated parallel
// unit-test threads cannot close procfs descriptors mid-observation.
fn isolated_child(test: &str) -> bool {
    const KEY: &str = "USERIO_WAL_STAGE_FIXTURE_CHILD";
    if std::env::var(KEY).ok().as_deref() == Some(test) {
        return true;
    }
    let (_, module) = module_path!()
        .split_once("::")
        .expect("fixture module path");
    let name = format!("{module}::{test}");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name, "--test-threads=1", "--nocapture"])
        .env(KEY, test)
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}
{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "userio-staged-wal-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        Self(root)
    }
    fn connection(&self) -> Connection {
        let path = self.0.join("candidate.sqlite3");
        drop(
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .unwrap(),
        );
        let db = Connection::open_with_flags_and_vfs(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
            "unix",
        )
        .unwrap();
        db.execute_batch(
            "CREATE TABLE fixture(value TEXT); INSERT INTO fixture VALUES('preserved');",
        )
        .unwrap();
        db.busy_timeout(Duration::from_millis(9_991)).unwrap();
        db
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn exact_audited_wal_policy_on_stage_uses_same_connection_and_durable_backup() {
    if !isolated_child("exact_audited_wal_policy_on_stage_uses_same_connection_and_durable_backup")
    {
        return;
    }
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    let policy = select(Some("9_991"), Some("321"), Some("2097152"));
    let staged = stage_fixture_wal(db, &path, &backup.0, 123, policy).unwrap();
    let value = |name| {
        staged
            .connection
            .pragma_query_value(None, name, |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(
        staged
            .connection
            .pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    assert_eq!(
        (
            value("busy_timeout"),
            value("synchronous"),
            value("wal_autocheckpoint"),
            value("journal_size_limit")
        ),
        (9_991, 1, 321, 2097152)
    );
    assert_eq!(
        fs::metadata(source.0.join("candidate.sqlite3-wal"))
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        fs::metadata(source.0.join("candidate.sqlite3-shm"))
            .unwrap()
            .len(),
        32768
    );
    let (name, receipt, _, _) = staged.backup.evidence();
    assert!(backup.0.join(receipt).is_file());
    staged
        .connection
        .execute("INSERT INTO fixture VALUES('new stage only')", [])
        .unwrap();
    let old =
        Connection::open_with_flags(backup.0.join(name), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        old.query_row("SELECT count(*) FROM fixture", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        staged
            .connection
            .query_row("SELECT count(*) FROM fixture", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[test]
fn refuses_active_stage_before_mode_or_backup() {
    if !isolated_child("refuses_active_stage_before_mode_or_backup") {
        return;
    }
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    db.execute_batch("BEGIN IMMEDIATE; INSERT INTO fixture VALUES('uncommitted');")
        .unwrap();
    assert!(matches!(
        stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None)),
        Err(StagedWalError::BeforeRefused)
    ));
    assert_eq!(fs::read_dir(&backup.0).unwrap().count(), 0);
    let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))
            .unwrap(),
        "delete"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM fixture", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn retained_wal_rehearses_actual_constructor_and_preserves_original_stage() {
    if !isolated_child("retained_wal_rehearses_actual_constructor_and_preserves_original_stage") {
        return;
    }
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    db.execute_batch("PRAGMA user_version=17").unwrap();
    let staged =
        stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None)).unwrap();
    let receipt = staged.rehearse_constructor().unwrap();
    use crate::ordinary_base_order_observation::postbase::{MissingPostBasePhase, PostBaseStage};
    assert!(receipt.observed.contains(&PostBaseStage::SemanticV2));
    assert!(receipt
        .missing
        .contains(&MissingPostBasePhase::WritableCustody));
    assert_eq!(receipt.additives.base.unchanged_marker, 17);
    assert_eq!(
        staged
            .connection
            .query_row("SELECT value FROM fixture", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "preserved"
    );
    assert_eq!(staged.connection.query_row("SELECT count(*) FROM main.sqlite_schema WHERE name='users' OR name='conversations'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    assert_eq!(
        fs::metadata(source.0.join("candidate.sqlite3-wal"))
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn retained_wal_rehearsal_refuses_late_incompatible_schema_without_source_mutation() {
    if !isolated_child(
        "retained_wal_rehearsal_refuses_late_incompatible_schema_without_source_mutation",
    ) {
        return;
    }
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    db.execute_batch("CREATE TABLE search_vector_meta(unexpected TEXT)")
        .unwrap();
    let staged =
        stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None)).unwrap();
    assert!(matches!(
        staged.rehearse_constructor(),
        Err(StagedRehearsalError::Ordinary(_))
    ));
    assert_eq!(staged.connection.query_row("SELECT count(*) FROM main.sqlite_schema WHERE name='users' OR name='conversations'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    assert_eq!(
        fs::metadata(source.0.join("candidate.sqlite3-wal"))
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn actual_retained_file_constructor_rolls_back_without_authorizing_other_file() {
    if !isolated_child("actual_retained_file_constructor_rolls_back_without_authorizing_other_file")
    {
        return;
    }
    let source = Fixture::new();
    let backup = Fixture::new();
    let other = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    db.execute_batch("PRAGMA user_version=17").unwrap();
    let mut other_db = other.connection();
    let mut tx = other_db.transaction().unwrap();
    assert!(crate::auth_base_schema::stage_auth_schema(&mut tx).is_err());
    tx.rollback().unwrap();
    let mut staged =
        stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None)).unwrap();
    let receipt = staged.stage_file_constructor().unwrap();
    use crate::ordinary_base_order_observation::postbase::{MissingPostBasePhase, PostBaseStage};
    assert!(receipt.observed.contains(&PostBaseStage::SemanticV2));
    assert!(receipt
        .missing
        .contains(&MissingPostBasePhase::WritableCustody));
    assert_eq!(receipt.additives.base.unchanged_marker, 17);
    assert_eq!(
        staged
            .connection
            .query_row("SELECT value FROM fixture", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "preserved"
    );
    assert_eq!(staged.connection.query_row("SELECT count(*) FROM main.sqlite_schema WHERE name='users' OR name='conversations'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    let mut tx = other_db.transaction().unwrap();
    assert!(crate::auth_base_schema::stage_auth_schema(&mut tx).is_err());
    tx.rollback().unwrap();
}

#[test]
fn actual_retained_file_constructor_refuses_attachment_and_late_error() {
    if !isolated_child("actual_retained_file_constructor_refuses_attachment_and_late_error") {
        return;
    }
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    db.execute_batch("CREATE TABLE search_vector_meta(unexpected TEXT)")
        .unwrap();
    let mut staged =
        stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None)).unwrap();
    staged
        .connection
        .execute_batch("ATTACH ':memory:' AS other")
        .unwrap();
    assert!(matches!(
        staged.stage_file_constructor(),
        Err(StagedRehearsalError::StageChanged)
    ));
    staged.connection.execute_batch("DETACH other").unwrap();
    assert!(matches!(
        staged.stage_file_constructor(),
        Err(StagedRehearsalError::Ordinary(_))
    ));
    assert_eq!(staged.connection.query_row("SELECT count(*) FROM main.sqlite_schema WHERE name='users' OR name='conversations'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

#[test]
fn retained_constructor_owns_scalar_before_existing_trigger_and_cleans_on_rollback() {
    if !isolated_child(
        "retained_constructor_owns_scalar_before_existing_trigger_and_cleans_on_rollback",
    ) {
        return;
    }
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    db.execute_batch(
        "CREATE TABLE conversations (
        user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_key TEXT NOT NULL,
        route_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,
        identity_id TEXT,response_mode TEXT NOT NULL DEFAULT 'approve',updated_at REAL NOT NULL,
        PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key));
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at)
        VALUES('fictional','chat','sms:chat','route','sms','Example',1);
        CREATE TRIGGER fixture_existing_text AFTER UPDATE ON conversations BEGIN
            SELECT userio_search_text(new.sender);
        END;",
    )
    .unwrap();
    let mut staged =
        stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None)).unwrap();
    let registered = |db: &Connection| {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_function_list WHERE name='userio_search_text')",
            [],
            |r| r.get::<_, bool>(0),
        )
        .unwrap()
    };
    assert!(!registered(&staged.connection));
    assert!(staged.stage_file_constructor().is_ok());
    assert!(!registered(&staged.connection));
    assert_eq!(
        staged
            .connection
            .query_row("SELECT sender FROM conversations", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "Example"
    );
    staged
        .connection
        .create_scalar_function(
            "userio_search_text",
            1,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8,
            |_| Ok("fixture-other"),
        )
        .unwrap();
    assert!(matches!(
        staged.stage_file_constructor(),
        Err(StagedRehearsalError::Scalar)
    ));
    assert_eq!(
        staged
            .connection
            .query_row("SELECT userio_search_text('x')", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "fixture-other"
    );
}

#[test]
fn existing_owner_selected_stage_commits_exact_native_constructor_only() {
    if !isolated_child("existing_owner_selected_stage_commits_exact_native_constructor_only") {
        return;
    }
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    db.execute_batch("CREATE TABLE users (
        id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
        password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
        role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL,
        auth_kind TEXT NOT NULL DEFAULT 'password');
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        INSERT INTO users VALUES('fictional-owner','fixture',X'01',X'02',1,'owner',1,1,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let staged =
        stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None)).unwrap();
    let activated = staged.activate_selected().unwrap();
    assert_eq!(activated.marker(), 1);
    #[cfg(feature = "raw-http-transport")]
    {
        let mut primary = activated.attach_read_store().unwrap();
        primary.with_connected_owner(|store, owner, writer| {
            assert_eq!(owner.current_identity(store).unwrap().user_id(), "fictional-owner");
            assert!(!owner.matches_presented_authorization("Bearer fictional-owner"));
            assert!(!owner.matches_presented_authorization(""));
            let second = crate::ReadStore { connection: Connection::open_in_memory().unwrap() };
            assert!(owner.current_identity(&second).is_err());
            assert!(!writer.is_readonly("main").unwrap());
            assert_eq!(writer.query_row("SELECT value FROM settings WHERE key='service_owner_user_id'", [], |r| r.get::<_, String>(0)).unwrap(), "fictional-owner");
        }).unwrap();
        #[cfg(all(feature = "max-native-provider-config", feature = "gmail-native-imap"))]
        {
            use crate::configured_owner_principal::configured_connected_worker::{
                ConnectedPollWorker, SlotOutcome,
            };
            // The real provider dispatcher has nothing to call before any
            // selected account exists. This actual stage needs no network.
            let (summary, durable) = ConnectedPollWorker::default().iteration(&mut primary, || 0.0).unwrap();
            assert_eq!(summary.selected, 0);
            assert_eq!(durable.durable_pages, 0);
            primary.with_primary(|_, writer| writer.execute_batch("
                INSERT INTO users VALUES('other-user','other-display',X'03',X'04',1,'user',2,2,'password');
                INSERT INTO provider_accounts VALUES
                  ('fictional-owner','email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa','email','fixture',1,0,'connector:aaaaaaaaaaaaaaaaaaaaaaaa',1),
                  ('fictional-owner','max:2','max','fixture',1,0,'connector:bbbbbbbbbbbbbbbbbbbbbbbb',1),
                  ('fictional-owner','max:3','max','fixture',0,0,'connector:cccccccccccccccccccccccc',1),
                  ('fictional-owner','vk:1','vk','fixture',1,0,'connector:dddddddddddddddddddddddd',1),
                  ('foreign','max:4','max','fixture',1,0,'connector:eeeeeeeeeeeeeeeeeeeeeeee',1),
                  ('other-user','max:2','max','fixture',1,0,'connector:ffffffffffffffffffffffff',1);
            ").unwrap()).unwrap();
            let mut worker = ConnectedPollWorker::default();
            let mut actual = Vec::new();
            // The actual activated stage + retained scope supply exact slots.
            // Provider effects are replaced only in this fixture: no sockets.
            let first = worker.iteration_with(&mut primary, || 1.0, |store, owner, slot, writer| {
                let identity = owner.current_identity(store).unwrap();
                assert_eq!(owner.observe_current_writer_identity(writer).unwrap().user_id(), identity.user_id());
                assert!(!owner.matches_presented_authorization("Bearer fictional-owner"));
                let alien_writer = Connection::open_in_memory().unwrap();
                assert!(owner.observe_current_writer_identity(&alien_writer).is_err());
                actual.push(format!("{}:{}",identity.user_id(),slot.account_id()));
                if identity.user_id()=="fictional-owner" && slot.account_id()=="max:2" { SlotOutcome::Failed } else { SlotOutcome::Completed }
            }).unwrap();
            if cfg!(feature="vk-native-provider-config") {
                assert_eq!(actual, ["fictional-owner:email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa", "fictional-owner:max:2", "fictional-owner:vk:1", "other-user:max:2"]);
                assert_eq!((first.selected, first.completed, first.failed, first.skipped), (6,3,1,2));
            }else{
                assert_eq!(actual, ["fictional-owner:email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa", "fictional-owner:max:2", "other-user:max:2"]);
                assert_eq!((first.selected, first.completed, first.failed, first.skipped), (6,2,1,3));
            }
            assert_eq!(first.wait.as_secs(), 15);
            actual.clear();
            let second = worker.iteration_with(&mut primary, || 60.9, |store, owner, slot, _| {
                actual.push(format!("{}:{}",owner.current_identity(store).unwrap().user_id(),slot.account_id())); SlotOutcome::Completed
            }).unwrap();
            if cfg!(feature="vk-native-provider-config"){
                assert_eq!(actual, ["fictional-owner:email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa", "fictional-owner:vk:1", "other-user:max:2"]);
            }else{assert_eq!(actual, ["fictional-owner:email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa", "other-user:max:2"]);}
            assert_eq!(second.deferred, 1);
            let fatal = worker.iteration_with(&mut primary, || 61.0, |store, owner, slot, _| {
                if owner.current_identity(store).unwrap().user_id()=="fictional-owner" && slot.account_id()=="max:2" { SlotOutcome::Fatal } else { SlotOutcome::Completed }
            });
            assert!(fatal.is_err());
            assert!(worker.iteration_with(&mut primary, || 100.0, |_, _, _, _| panic!("uncertain writer must not run again")).is_err());
            #[cfg(feature="matrix-native-provider-config")]
            {
                use crate::configured_owner_principal::{configured_connected_worker::SelectedSlot,configured_post_ingress_consumer::consume_selected_listener_queue};
                primary.with_primary(|_,writer| {
                    writer.execute_batch(include_str!("inbound_listener_queue_schema.sql")).unwrap();
                    writer.execute_batch("
                      INSERT INTO provider_accounts VALUES('other-user','matrix:0000000000000000000000000001','matrix','@owner:fixture.invalid',1,0,'connector:aaaaaaaaaaaaaaaaaaaaaaaa',1);
                      INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref)
                        VALUES('other-user','fixture-room','matrix:0000000000000000000000000001:!room:fixture.invalid','matrix-read-only','matrix:0000000000000000000000000001','@a:fixture.invalid',NULL,'approve',1,'unknown','!room:fixture.invalid','matrix:0000000000000000000000000001');
                      INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at)
                        VALUES('other-user','matrix:0000000000000000000000000001','!room:fixture.invalid:$event','fixture-room','@a:fixture.invalid','fictional','incoming',1);
                      INSERT INTO post_ingress_listener_queue(user_id,source,account_ref,message_id,conversation_id,created_at)
                        VALUES('other-user','matrix:0000000000000000000000000001','matrix:0000000000000000000000000001','!room:fixture.invalid:$event','fixture-room',1);
                    ").unwrap();
                }).unwrap();
                let mut selected_matrix=0;
                let summary=ConnectedPollWorker::default().iteration_with(&mut primary,||1.0,|store,owner,slot,writer|{
                    if matches!(&slot,SelectedSlot::Matrix(_)) {
                        assert_eq!(owner.current_identity(store).unwrap().user_id(),"other-user");
                        let receipt=consume_selected_listener_queue(store,owner,writer,2.0).unwrap();
                        assert_eq!((receipt.retired,receipt.pending),(1,0));
                        selected_matrix+=1;
                    }
                    SlotOutcome::Completed
                }).unwrap();
                assert_eq!(selected_matrix,1);
                assert_eq!(summary.selected,7);
            }
        }
        drop(primary);
    }
    #[cfg(not(feature = "raw-http-transport"))]
    drop(activated);
    let read = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        read.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        read.query_row(
            "SELECT value FROM settings WHERE key='service_owner_user_id'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "fictional-owner"
    );
    assert_eq!(read.query_row("SELECT count(*) FROM main.sqlite_schema WHERE name IN ('conversations','search_documents')", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
}

#[test]
fn selected_stage_cannot_activate_without_actual_existing_owner() {
    if !isolated_child("selected_stage_cannot_activate_without_actual_existing_owner") {
        return;
    }
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    let staged =
        stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None)).unwrap();
    assert!(staged.activate_selected().is_err());
    let read = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        read.query_row(
            "SELECT count(*) FROM main.sqlite_schema WHERE name='users' OR name='conversations'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}


#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_exact_search_uses_retained_coverage_cache() {
    if !isolated_child("raw_selected_stage_exact_search_uses_retained_coverage_cache") { return; }
    use crate::read_process_startup::raw_configured_transport::NativeConfiguredMetadataTransport;
    use serde_json::{json, Value};
    use std::{io::Write, net::{TcpListener, TcpStream}};
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    db.execute_batch("CREATE TABLE users (
        id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
        password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
        role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL,
        auth_kind TEXT NOT NULL DEFAULT 'password');
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        INSERT INTO users VALUES('fictional-owner','fixture',X'01',X'02',1,'owner',1,1,'password');
        INSERT INTO users VALUES('fictional-other','other',X'03',X'04',1,'user',1,1,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary = stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    primary.with_primary(|_,writer| writer.execute_batch("
        INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
          ('fictional-owner','capability:read','1',0),('fictional-owner','capability:download','1',0)
          ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','owned-chat','owned-key','route','telegram','sender',NULL,'approve',1,'direct','42','telegram:fixture'),
          ('fictional-other','foreign-chat','foreign-key','route','telegram','other',NULL,'approve',1,'direct','43','telegram:other');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at) VALUES
          ('fictional-owner','telegram','owned-hit','owned-chat','sender','alpha beta','incoming',1),
          ('fictional-other','telegram','foreign-hit','foreign-chat','other','alpha beta','incoming',2);
        INSERT INTO provider_accounts VALUES('fictional-owner','telegram:fixture','telegram','fixture account',1,0,'connector:fixture',1);
        INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename) VALUES
          ('fictional-owner','telegram','owned-hit',0,'document','text/plain','file.txt'),
          ('fictional-owner','telegram','owned-hit',1,'document','text/plain','old.txt'),
          ('fictional-owner','telegram','owned-hit',2,'document','text/plain','unverified.txt');
        INSERT INTO attachment_search_revision(user_id,source,message_id,idx,revision) VALUES
          ('fictional-owner','telegram','owned-hit',0,0),('fictional-owner','telegram','owned-hit',1,0);
        INSERT INTO attachment_search_text(user_id,source,message_id,idx,text) VALUES
          ('fictional-owner','telegram','owned-hit',0,'omega attachment'),
          ('fictional-owner','telegram','owned-hit',1,'stale document'),
          ('fictional-owner','telegram','owned-hit',2,'missing receipt');
        UPDATE message_attachments SET filename='replaced.txt' WHERE user_id='fictional-owner' AND source='telegram' AND message_id='owned-hit' AND idx=1;
    ").unwrap()).unwrap();
    let policy = crate::auth_startup_config::fictional_auth_startup("fictional-stage-search","").unwrap();
    let transport = NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let search = |query: &str, mode: &str, auth: &str| {
        let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"userio.channels.search",
          "arguments":{"query":query,"scope":"message","mode":mode,"match_type":"exact","limit":10}}}).to_string();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream) {
            Ok(request)=>transport.serve_dispatch_received(request).unwrap(),
            Err(reply)=>reply,
        }
    };
    let first=search("alpha beta","text","fictional-stage-search");
    assert_eq!(first.status,200);
    let payload=&first.body["result"]["structuredContent"];
    assert_eq!(payload["results"].as_array().unwrap().len(),1);
    assert_eq!(payload["results"][0]["message_id"],"owned-hit");
    assert_eq!(payload["coverage"]["text"]["messages"],1);
    let second=search("alpha beta","text","fictional-stage-search");
    assert_eq!(second.status,200);
    assert!(second.body["result"]["structuredContent"]["coverage"]["text"]["age_seconds"].as_u64().is_some());
    let extract = search("omega attachment","text","fictional-stage-search");
    assert_eq!(extract.status,200);
    let extract = &extract.body["result"]["structuredContent"];
    assert_eq!(extract["results"].as_array().unwrap().len(),1);
    assert_eq!(extract["results"][0]["message_id"],"owned-hit");
    assert_eq!(extract["results"][0]["snippet"],"alpha beta");
    assert!(!extract["results"][0].to_string().contains("omega attachment"));
    let invalidated = search("stale document","text","fictional-stage-search");
    assert_eq!(invalidated.status,200);
    assert_eq!(invalidated.body["result"]["structuredContent"]["results"],json!([]));
    assert_eq!(search("missing receipt","text","fictional-stage-search").status,503);
    let hybrid=search("alpha beta","hybrid","fictional-stage-search");
    assert_eq!(hybrid.status,200);
    assert_eq!(hybrid.body["result"]["structuredContent"]["semantic"],json!({"available":false,"reason":"not_configured"}));
    assert_eq!(hybrid.body["result"]["structuredContent"]["mode_used"],"text");
    assert_ne!(search("alpha beta","text","wrong-stage-search").body["result"]["structuredContent"]["ok"],Value::Bool(true));
}

#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_stored_channel_chat_history_and_expiry() {
    if !isolated_child("raw_selected_stage_stored_channel_chat_history_and_expiry") { return; }
    use crate::read_process_startup::raw_configured_transport::NativeConfiguredMetadataTransport;
    use serde_json::{json, Value};
    use std::{io::Write, net::{TcpListener, TcpStream}};
    let source=Fixture::new();
    let backup=Fixture::new();
    let path=source.0.join("candidate.sqlite3");
    let db=source.connection();
    db.execute_batch("CREATE TABLE users (
        id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
        password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
        role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL,
        auth_kind TEXT NOT NULL DEFAULT 'password');
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        INSERT INTO users VALUES('fictional-owner','fixture',X'01',X'02',1,'owner',1,1,'password');
        INSERT INTO users VALUES('fictional-other','other',X'03',X'04',1,'user',1,1,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary=stage_fixture_wal(db,&path,&backup.0,123,select(Some("9_991"),None,None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    primary.with_primary(|_,writer|{
        writer.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
          ('fictional-owner','capability:read','1',0),('fictional-owner','capability:send','0',0)
          ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
          INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','owned-chat','owned-key','route','sms','sender',NULL,'approve',1,'direct','42','sms:fixture'),
          ('fictional-other','foreign-chat','foreign-key','route','sms','other',NULL,'approve',1,'direct','43','sms:foreign');
          INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at) VALUES
          ('fictional-owner','sms','owned-message','owned-chat','sender','fixture body','incoming',1),
          ('fictional-other','sms','foreign-message','foreign-chat','other','foreign body','incoming',2);
          INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','phone-chat','phone-key','route','phone','fixture phone',NULL,'approve',4,'direct','44','phone:fixture'),
          ('fictional-owner','phone-ordinary','phone-ordinary-key','route','phone','fixture ordinary',NULL,'approve',2,'direct','45','phone:fixture');
          INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at) VALUES
          ('fictional-owner','phone','phone-a','phone-chat','fixture phone','ordinary older','incoming',1),
          ('fictional-owner','phone','phone-b','phone-chat','fixture phone','ordinary newer','incoming',2),
          ('fictional-owner','phone','phone-c','phone-chat','fixture phone','Звонок завершён','system',3),
          ('fictional-owner','phone','phone-d','phone-chat','fixture phone','anchor','incoming',4),
          ('fictional-owner','phone','phone-ordinary-a','phone-ordinary','fixture ordinary','ordinary text','incoming',2);
          INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,transcript,transcription_status) VALUES
          ('fictional-owner','sms','owned-message',0,'voice','audio/ogg','fixture.ogg','fixture transcript','completed'),
          ('fictional-owner','sms','owned-message',1,'photo','image/png','fixture.png',NULL,NULL);
          INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt) VALUES
          ('fictional-owner','owned-expiry','owned-chat','fixture expired','proposed',1,NULL),
          ('fictional-other','foreign-expiry','foreign-chat','fixture foreign','proposed',1,NULL);").unwrap();
        for (id,bearer,owner,scope) in [
            ("fixture-chat-full","fictional-chat-full","fictional-owner","full_access"),
            ("fixture-chat-ro","fictional-chat-ro","fictional-owner","read_only"),
            ("fixture-chat-foreign","fictional-chat-foreign","fictional-other","full_access"),
        ] {
            writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES(?1,?2,?3,1,'personal','access',?4)",rusqlite::params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
        }
    }).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup("fictional-stage-service","").unwrap();
    let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let read=|arguments:Value,auth:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.channels.read","arguments":arguments}}).to_string();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream) {Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
    };
    let args=json!({"channel":"sms","chat_id":"owned-chat","include_images":false});
    let good=read(args.clone(),"fictional-chat-full");
    assert_eq!(good.status,200);
    let body=&good.body["result"]["structuredContent"];
    assert_eq!(body["ok"],true);
    assert_eq!(body["chat"]["id"],"owned-chat");
    assert_eq!(body["chat"]["messages"][0]["message_id"],"owned-message");
    assert!(body["chat"]["drafts"].as_array().unwrap().iter().all(|d| d["id"]!="owned-expiry"));
    assert_eq!(body["media_delivery"][0]["reason"],"caller_opted_out");
    assert_eq!(body["media_delivery"][1]["ai_input"],"transcript_only");
    assert_eq!(body["media_delivery"][1]["audio_bytes_included"],false);
    assert_ne!(read(args.clone(),"fictional-chat-ro").body["result"]["structuredContent"]["ok"],true);
    assert_ne!(read(args.clone(),"fictional-stage-service").body["result"]["structuredContent"]["ok"],true);
    assert_ne!(read(json!({"channel":"sms","chat_id":"foreign-chat","include_images":false}),"fictional-chat-full").body["result"]["structuredContent"]["ok"],true);
    for args in [
        json!({"channel":"mail","chat_id":"owned-chat","include_images":false}),
        json!({"channel":"sms","chat_id":"owned-chat","ignored_chats":["owned-chat"],"include_images":false}),
        json!({"channel":"telegram","chat_id":"owned-chat","include_images":false}),
        json!({"channel":"sms","chat_id":"owned-chat","history_limit":5,"include_images":false}),
        json!({"channel":"sms","chat_id":"owned-chat","include_images":true}),
    ] { assert_ne!(read(args,"fictional-chat-full").body["result"]["structuredContent"]["ok"],true); }
    let one=read(json!({"channel":"sms","message_id":"owned-message","include_images":false}),"fictional-chat-full");
    assert_eq!(one.body["result"]["structuredContent"]["message"]["message_id"],"owned-message");
    let phone_get=|target:&str,auth:&str|{
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"GET {target} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\n\r\n").unwrap();
        let(mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream){Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
    };
    let detail=phone_get("/v1/conversations/phone-ordinary","fictional-chat-full");
    assert_eq!(detail.status,200);assert_eq!(detail.body["id"],"phone-ordinary");assert_eq!(detail.body["messages"][0]["message_id"],"phone-ordinary-a");assert_eq!(detail.body["phone_history"]["oldest_id"],"phone-ordinary-a");assert_eq!(detail.body["phone_history"]["has_more"],false);
    assert_eq!(phone_get("/v1/conversations/phone-chat","fictional-chat-full").status,503);
    let page=phone_get("/v1/conversations/phone-chat/phone-history?before=phone-c&limit=1","fictional-chat-full");
    assert_eq!(page.status,200);assert_eq!(page.body["conversation_id"],"phone-chat");assert_eq!(page.body["messages"][0]["message_id"],"phone-b");assert_eq!(page.body["oldest_id"],"phone-b");assert_eq!(page.body["has_more"],true);
    assert_eq!(phone_get("/v1/conversations/phone-chat/phone-history?before=phone-b&limit=1","fictional-chat-full").body["messages"][0]["message_id"],"phone-a");
    assert_eq!(phone_get("/v1/conversations/phone-chat/phone-history?before=phone-d&limit=1","fictional-chat-full").status,503);
    assert_eq!(phone_get("/v1/conversations/phone-chat/phone-history?before=unknown","fictional-chat-full").status,400);
    assert_ne!(phone_get("/v1/conversations/phone-chat/phone-history?before=phone-c","fictional-chat-foreign").status,200);
    let audio_get=|target:&str,auth:&str|{
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"GET {target} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nRange: bytes=0-3\r\n\r\n").unwrap();
        let(mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream){
            Ok(req)=>match transport.serve_phone_audio_received(req){crate::NativePhoneAudioReply::Json{reply,..}=>reply.status,_=>panic!("unproved recording cannot stream")},
            Err(reply)=>reply.status,
        }
    };
    assert_eq!(audio_get("/v1/conversations/phone-chat/call-audio/phone-c/caller","fictional-chat-full"),503);
    assert_eq!(audio_get("/v1/conversations/phone-chat/call-audio/phone-a/caller","fictional-chat-full"),404);
    assert_ne!(audio_get("/v1/conversations/phone-chat/call-audio/phone-c/caller","fictional-chat-foreign"),200);
    drop(transport);
    let db=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM drafts WHERE id='owned-expiry'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(db.query_row("SELECT count(*) FROM drafts WHERE id='foreign-expiry'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
}

#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_literal_first_contact_prepares_canonical_draft_once() {
    if !isolated_child("raw_selected_stage_literal_first_contact_prepares_canonical_draft_once") {return;}
    use crate::read_process_startup::raw_configured_transport::NativeConfiguredMetadataTransport;
    use serde_json::{json,Value};
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let source=Fixture::new();
    let backup=Fixture::new();
    let path=source.0.join("candidate.sqlite3");
    let db=source.connection();
    db.execute_batch("CREATE TABLE users (
        id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
        password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
        role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL,
        auth_kind TEXT NOT NULL DEFAULT 'password');
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        INSERT INTO users VALUES('fictional-owner','fixture',X'01',X'02',1,'owner',1,1,'password');
        INSERT INTO users VALUES('fictional-other','other',X'03',X'04',1,'user',1,1,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary=stage_fixture_wal(db,&path,&backup.0,123,select(Some("9_991"),None,None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    primary.with_primary(|_,writer|{
        writer.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
          ('fictional-owner','capability:send','1',0) ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
          INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
          ('fictional-owner','whatsapp:fixture','whatsapp','fixture WA',1,1,'fixture-only',1),
          ('fictional-owner','whatsapp:other','whatsapp','other WA',1,1,'fixture-only',1),
          ('fictional-owner','sms:fixture','sms','fixture SMS',1,1,'sms-native:default',1),
          ('fictional-owner','sms:disabled','sms','disabled',1,1,'fixture-only',0),
          ('fictional-owner','telegram:fixture','telegram','fixture live',1,1,'fixture-only',1),
          ('fictional-other','sms:foreign','sms','foreign',1,1,'fixture-only',1);
          INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','conflict-chat','whatsapp:79990000001','whatsapp-reply','whatsapp','79990000001',NULL,'approve',1,'direct','79990000001','whatsapp:other');").unwrap();
        for (id,bearer,scope) in [("fixture-prepare-full","fictional-prepare-full","full_access"),("fixture-prepare-ro","fictional-prepare-ro","read_only")] {
            writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES(?1,'fictional-owner',?2,1,'personal','access',?3)",rusqlite::params![id,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
        }
    }).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup("fictional-prepare-service","").unwrap();
    let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let prepare=|arguments:Value,auth:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.messages.prepare","arguments":arguments}}).to_string();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream) {Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
    };
    let wa=json!({"account_ref":"whatsapp:fixture","identifier":"+7 (999) 000-00-00","text":"  fixture text  ","request_id":"fixture-wa-request-01"});
    let first=prepare(wa.clone(),"fictional-prepare-full");
    assert_eq!(first.status,200);
    let first=&first.body["result"]["structuredContent"];
    assert_eq!(first["ok"],true);
    assert_eq!(first["conversation_id"],"conv_416c4258fdf1cff6f2c641f7");
    assert_eq!(first["draft_id"],"draft_web_ae96c27a2c96366c355f8b20cc3a494b355e42c82830d0643efaae445a928679");
    assert_eq!(first["peer"]["peer_id"],"79990000000");
    assert_eq!(first["body"],"fixture text");
    assert_eq!(first["status"],"proposed");
    assert_eq!(first["approval_required"],true);
    assert_eq!(prepare(wa.clone(),"fictional-prepare-full").body["result"]["structuredContent"],*first);
    assert_eq!(prepare(wa.clone(),"fictional-prepare-service").body["result"]["structuredContent"]["draft_id"],first["draft_id"]);
    let sms=prepare(json!({"account_ref":"sms:fixture","identifier":"8 (999) 000-00-00","text":"fixture sms text","request_id":"fixture-sms-request-01"}),"fictional-prepare-full");
    assert_eq!(sms.status,200);
    let sms=&sms.body["result"]["structuredContent"];
    assert_eq!(sms["conversation_id"],"conv_18aa474e266ed03bbc1bf313");
    assert_eq!(sms["draft_id"],"draft_web_d563d0da08d57141519b6dc151eac416c15b68cd9262273b74110a0fdbf72617");
    assert_eq!(sms["peer"]["peer_id"],"+79990000000");
    assert_ne!(prepare(wa.clone(),"fictional-prepare-ro").body["result"]["structuredContent"]["ok"],true);
    for args in [
        json!({"account_ref":"whatsapp:fixture","identifier":"79990000002","text":"fixture text","request_id":"fixture-wa-request-01"}),
        json!({"account_ref":"whatsapp:fixture","identifier":"79990000001","text":"fixture text","request_id":"fixture-conflict-01"}),
        json!({"account_ref":"sms:foreign","identifier":"79990000000","text":"fixture text","request_id":"fixture-foreign-01"}),
        json!({"account_ref":"sms:disabled","identifier":"79990000000","text":"fixture text","request_id":"fixture-disabled-01"}),
        json!({"account_ref":"telegram:fixture","identifier":"@fixture","text":"fixture text","request_id":"fixture-telegram-01"}),
        json!({"account_ref":"sms:fixture","identifier":"79990000000","text":"fixture text","request_id":"fixture-media-01","media":[]}),
    ] { assert_ne!(prepare(args,"fictional-prepare-full").body["result"]["structuredContent"]["ok"],true); }
    drop(transport);
    let db=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM conversations",[],|row|row.get::<_,i64>(0)).unwrap(),3);
    assert_eq!(db.query_row("SELECT account_ref FROM conversations WHERE id='conflict-chat'",[],|row|row.get::<_,String>(0)).unwrap(),"whatsapp:other");
    assert_eq!(db.query_row("SELECT count(*) FROM conversations WHERE id='conv_8aab34a4d96727fb25cbc398'",[],|row|row.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(db.query_row("SELECT count(*) FROM drafts WHERE status='proposed' AND outbox_receipt IS NULL",[],|row|row.get::<_,i64>(0)).unwrap(),2);
}

#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_stored_messenger_history_exact_cursor_and_source() {
    if !isolated_child("raw_selected_stage_stored_messenger_history_exact_cursor_and_source"){return;}
    use crate::read_process_startup::raw_configured_transport::NativeConfiguredMetadataTransport;
    use serde_json::{json,Value};
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let source=Fixture::new();
    let backup=Fixture::new();
    let path=source.0.join("candidate.sqlite3");
    let db=source.connection();
    db.execute_batch("CREATE TABLE users (
        id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
        password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
        role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL,
        auth_kind TEXT NOT NULL DEFAULT 'password');
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        INSERT INTO users VALUES('fictional-owner','fixture',X'01',X'02',1,'owner',1,1,'password');
        INSERT INTO users VALUES('fictional-other','other',X'03',X'04',1,'user',1,1,'password');
        INSERT INTO users VALUES('link_fixture','linked',X'05',X'06',1,'user',1,1,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary=stage_fixture_wal(db,&path,&backup.0,123,select(Some("9_991"),None,None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    primary.with_primary(|_,writer|{
        writer.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
          ('fictional-owner','capability:read','1',0),('fictional-owner','capability:send','0',0)
          ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
          INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
          ('fictional-owner','sms:fixture','sms','fixture SMS',1,0,'fixture-only',1),
          ('fictional-owner','whatsapp:fixture','whatsapp','fixture WA',1,0,'fixture-only',1),
          ('fictional-owner','sms:disabled','sms','disabled',0,1,'fixture-only',1),
          ('fictional-other','sms:foreign','sms','foreign',1,1,'fixture-only',1),
          ('link_fixture','sms:linked','sms','linked',1,1,'fixture-only',1);
          INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','history-chat','owned-key','sms','sms','+79990000000',NULL,'approve',1,'direct','+79990000000','sms:fixture'),
          ('fictional-other','foreign-chat','foreign-key','sms','sms','other',NULL,'approve',1,'direct','43','sms:foreign'),
          ('link_fixture','link-chat','link-key','sms','sms','linked',NULL,'approve',1,'direct','44','sms:linked');
          INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,direction,received_at,deleted_at) VALUES
          (100,'fictional-owner','sms','m1','history-chat','+79990000000','first','incoming',1,NULL),
          (101,'fictional-owner','sms','m2','history-chat','+79990000000','second','incoming',2,NULL),
          (102,'fictional-owner','sms','m3','history-chat','+79990000000','third','outgoing',2,NULL),
          (103,'fictional-owner','sms','deleted','history-chat','+79990000000','deleted','incoming',3,4),
          (104,'fictional-other','sms','foreign','foreign-chat','other','foreign body','incoming',4,NULL);
          INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,attachment_id) VALUES
          ('fictional-owner','sms','m2',7,'document','text/plain','fixture.txt',4,'fixture-media');
          INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt) VALUES
          ('fictional-owner','owned-history-expiry','history-chat','fixture expired','proposed',1,NULL),
          ('fictional-other','foreign-history-expiry','foreign-chat','fixture foreign','proposed',1,NULL);").unwrap();
        for (id,bearer,owner) in [("fixture-history","fictional-history-full","fictional-owner"),("fixture-linked-history","fictional-linked-history","link_fixture")] {
            writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES(?1,?2,?3,1,'personal','access','full_access')",rusqlite::params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice()]).unwrap();
        }
    }).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup_with_messenger_registry("fictional-history-service",Some("[]")).unwrap();
    assert!(policy.proves_empty_messenger_registry());
    assert!(!crate::auth_startup_config::fictional_auth_startup_with_messenger_registry("fictional-history-service",Some("[{}]")).unwrap().proves_empty_messenger_registry());
    assert!(!crate::auth_startup_config::fictional_auth_startup_with_messenger_registry("fictional-history-service",Some("")).unwrap().proves_empty_messenger_registry());
    let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let history=|arguments:Value,auth:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.messenger.history","arguments":arguments}}).to_string();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream) {Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
    };
    let args=json!({"account_ref":"sms:fixture","conversation_id":"history-chat","limit":2});
    let first=history(args.clone(),"fictional-history-full");
    assert_eq!(first.status,200);
    let first=&first.body["result"]["structuredContent"];
    assert_eq!(first["ok"],true);
    assert_eq!(first["schema"],"userio.messenger.v1");
    assert_eq!(first["mode"],"stored");
    assert_eq!(first["fresh"],false);
    assert_eq!(first["partial"],true);
    assert_eq!(first["more_stored"],true);
    assert_eq!(first["messages"][0]["source"]["message_id"],"m2");
    assert_eq!(first["messages"][0]["source"]["provider_message_id"],"m2");
    assert_eq!(first["messages"][0]["source"]["account_ref"],"sms:fixture");
    assert_eq!(first["messages"][0]["author"]["role"],"interlocutor");
    assert_eq!(first["messages"][0]["media"][0],json!({"kind":"document","filename":"fixture.txt","content_type":"text/plain","size":4,"idx":7,"message_id":"m2","attachment_index":0,"attachment_id":"fixture-media"}));
    assert_eq!(first["messages"][1]["source"]["message_id"],"m3");
    assert_eq!(first["messages"][1]["author"]["role"],"owner");
    assert_eq!(first["next_cursor"],"eyJhY2NvdW50X3JlZiI6InNtczpmaXh0dXJlIiwiYXQiOjIuMCwiY29udmVyc2F0aW9uX2lkIjoiaGlzdG9yeS1jaGF0Iiwicm93aWQiOjEwMX0=");
    let mut second=args.clone();second["cursor"]=first["next_cursor"].clone();
    let next=history(second.clone(),"fictional-history-full");
    assert_eq!(next.status,200);
    let next=&next.body["result"]["structuredContent"];
    assert_eq!(next["messages"].as_array().unwrap().len(),1);
    assert_eq!(next["messages"][0]["source"]["message_id"],"m1");
    assert_eq!(next["next_cursor"],"");
    assert_eq!(next["more_stored"],false);
    second["conversation_id"]=json!("foreign-chat");
    assert_ne!(history(second,"fictional-history-full").body["result"]["structuredContent"]["ok"],true);
    for args in [
        json!({"account_ref":"sms:foreign","conversation_id":"foreign-chat"}),
        json!({"account_ref":"sms:disabled","conversation_id":"history-chat"}),
        json!({"account_ref":"whatsapp:fixture","conversation_id":"history-chat"}),
        json!({"account_ref":"sms:fixture","conversation_id":"history-chat","refresh":true}),
        json!({"account_ref":"sms:fixture","conversation_id":"history-chat","cursor":"invalid"}),
    ] {assert_ne!(history(args,"fictional-history-full").body["result"]["structuredContent"]["ok"],true);}
    assert_ne!(history(json!({"account_ref":"sms:linked","conversation_id":"link-chat"}),"fictional-linked-history").body["result"]["structuredContent"]["ok"],true);
    drop(transport);
    let db=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM drafts WHERE id='owned-history-expiry'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(db.query_row("SELECT count(*) FROM drafts WHERE id='foreign-history-expiry'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
}

#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_exact_conversation_search_ranks_current_complete_contacts_and_messages() {
    if !isolated_child("raw_selected_stage_exact_conversation_search_ranks_current_complete_contacts_and_messages"){return;}
    use crate::read_process_startup::raw_configured_transport::NativeConfiguredMetadataTransport;
    use serde_json::{json,Value};
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let source=Fixture::new();
    let backup=Fixture::new();
    let path=source.0.join("candidate.sqlite3");
    let db=source.connection();
    db.execute_batch("CREATE TABLE users (
        id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
        password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
        role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL,
        auth_kind TEXT NOT NULL DEFAULT 'password');
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        INSERT INTO users VALUES('fictional-owner','fixture',X'01',X'02',1,'owner',1,1,'password');
        INSERT INTO users VALUES('fictional-other','other',X'03',X'04',1,'user',1,1,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary=stage_fixture_wal(db,&path,&backup.0,123,select(Some("9_991"),None,None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    primary.with_primary(|_,writer|{writer.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
          ('fictional-owner','capability:read','1',0),('fictional-owner','capability:download','1',0)
          ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
          INSERT INTO user_search_settings(user_id,enabled,updated_at) VALUES('fictional-owner',0,1);
          INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
          ('fictional-owner','sms:fixture','sms','fixture SMS',1,0,'fixture-only',1);
          INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','contact-chat','contact-key','sms','sms','Alpha Beta Person',NULL,'approve',10,'direct','42','sms:fixture'),
          ('fictional-owner','message-chat','message-key','sms','sms','Other',NULL,'approve',30,'direct','43','sms:fixture'),
          ('fictional-owner','attachment-chat','attachment-key','sms','sms','Another',NULL,'approve',40,'direct','44','sms:fixture'),
          ('fictional-owner','stale-chat','stale-key','sms','sms','Unrelated',NULL,'approve',40,'direct','45','sms:fixture'),
          ('fictional-other','foreign-chat','foreign-key','sms','sms','Alpha Beta Foreign',NULL,'approve',50,'direct','46','sms:foreign');
          INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at) VALUES
          ('fictional-owner','sms','contact-latest','contact-chat','Alpha Beta Person','latest context','incoming',20),
          ('fictional-owner','sms','message-old','message-chat','Other','alpha beta old','incoming',1),
          ('fictional-owner','sms','message-new','message-chat','Other','alpha beta newer','incoming',5),
          ('fictional-owner','sms','attachment-message','attachment-chat','Another','body not match','incoming',9);
          INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename) VALUES
          ('fictional-owner','sms','attachment-message',0,'document','text/plain','fixture.txt');
          INSERT INTO attachment_search_revision(user_id,source,message_id,idx,revision) VALUES('fictional-owner','sms','attachment-message',0,0);
          INSERT INTO attachment_search_text(user_id,source,message_id,idx,text) VALUES('fictional-owner','sms','attachment-message',0,'alpha beta');
          UPDATE search_documents SET text='stale token' WHERE user_id='fictional-owner' AND conversation_id='stale-chat' AND kind='contact';
    ").unwrap();
        writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES('fixture-list-full','fictional-owner',?1,1,'personal','access','full_access')",
            [crate::private_token_digest::credential_digest("fictional-list-full").as_slice()]).unwrap();
    }).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup("fictional-conversation-search","").unwrap();
    let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let call=|tool:&str,arguments:Value,auth:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":tool,"arguments":arguments}}).to_string();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream) {Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
    };
    let search=|args|call("userio.channels.search",args,"fictional-conversation-search");
    let list=|args|call("userio.channels.list",args,"fictional-list-full");
    let args=json!({"query":"alpha beta","scope":"conversation","mode":"text","match_type":"exact","limit":10});
    let first=search(args.clone());
    assert_eq!(first.status,200);
    let first=&first.body["result"]["structuredContent"];
    assert_eq!(first["scope"],"conversation");
    assert_eq!(first["mode_used"],"text");
    assert_eq!(first["semantic"],json!({"available":false,"enabled":false,"model":"","collection":"","dimensions":0}));
    assert_eq!(first["coverage"]["text"]["messages"],4);
    assert_eq!(first["coverage"]["text"]["conversations"],4);
    let hits=first["results"].as_array().unwrap();
    assert_eq!(hits.iter().map(|r|r["id"].as_str().unwrap()).collect::<Vec<_>>(),["contact-chat","attachment-chat","message-chat"]);
    assert_eq!(hits[0]["match_field"],"contact");
    assert_eq!(hits[0]["match_message_id"],"contact-latest");
    assert_eq!(hits[0]["preview"],"latest context");
    assert_eq!(hits[1]["match_field"],"message");
    assert_eq!(hits[1]["match_body"],"body not match");
    assert_eq!(hits[2]["match_message_id"],"message-new");
    assert_eq!(hits[2]["unread_count"],2);
    let mut page=args.clone();page["limit"]=json!(1);page["offset"]=json!(1);
    let second=search(page);
    assert_eq!(second.body["result"]["structuredContent"]["results"][0]["id"],"attachment-chat");
    let mut allowed=args.clone();allowed["limit"]=json!(1);allowed["conversation_ids"]=json!(["message-chat"]);
    assert_eq!(search(allowed).body["result"]["structuredContent"]["results"],json!([]));
    let mut all=args.clone();all["match_type"]=json!("all");all["limit"]=json!(1);
    assert_eq!(search(all.clone()).body["result"]["structuredContent"]["results"][0]["id"],"contact-chat");
    all["limit"]=json!(10);assert_eq!(search(all).status,503);
    let list_args=json!({"search":"alpha beta","scope":"conversation","mode":"text","match_type":"exact","limit":10});
    let listed=list(list_args.clone());
    assert_eq!(listed.status,200);
    let listed=&listed.body["result"]["structuredContent"];
    assert_eq!(listed["results"],first["results"]);
    assert_eq!(listed["chats"].as_array().unwrap().len(),3);
    assert_eq!(listed["chats"][0]["id"],"contact-chat");
    assert_eq!(listed["chats"][0]["channel"],"sms");
    assert_eq!(listed["chats"][0]["title"],"Alpha Beta Person");
    assert_eq!(listed["chats"][0]["last_message_snippet"],"latest context");
    assert_eq!(listed["chats"][0]["unread"],1);
    let message_list=list(json!({"search":"alpha beta","scope":"message","mode":"text","match_type":"exact","limit":10}));
    assert_eq!(message_list.status,200);
    assert_eq!(message_list.body["result"]["structuredContent"]["scope"],"message");
    assert!(message_list.body["result"]["structuredContent"].get("chats").is_none());
    let plain=list(json!({"channel":"sms","limit":10}));
    assert_eq!(plain.status,200);
    assert!(plain.body["result"]["structuredContent"]["chats"].as_array().is_some());
    assert!(plain.body["result"]["structuredContent"].get("results").is_none());
    assert_ne!(call("userio.channels.list",list_args,"fictional-conversation-search").body["result"]["structuredContent"]["ok"],true);
    let mut stale=args;stale["query"]=json!("stale token");
    assert_eq!(search(stale).status,503);
}

#[test]
fn raw_selected_stage_company_fetch_rechecks_current_eligibility() {
    if !isolated_child("raw_selected_stage_company_fetch_rechecks_current_eligibility"){return;}
    use crate::read_process_startup::raw_configured_transport::NativeConfiguredMetadataTransport;
    use serde_json::{json,Value};
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let source=Fixture::new();
    let backup=Fixture::new();
    let path=source.0.join("candidate.sqlite3");
    let db=source.connection();
    db.execute_batch("CREATE TABLE users (
        id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
        password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
        role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL,
        auth_kind TEXT NOT NULL DEFAULT 'password');
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        INSERT INTO users VALUES('fictional-owner','fixture',X'01',X'02',1,'owner',1,1,'password');
        INSERT INTO users VALUES('fictional-other','other',X'03',X'04',1,'user',1,1,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary=stage_fixture_wal(db,&path,&backup.0,123,select(Some("9_991"),None,None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    primary.with_primary(|_,writer|{writer.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
          ('fictional-owner','capability:read','1',0),('fictional-owner','capability:download','0',0)
          ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
          INSERT INTO user_search_settings(user_id,enabled,updated_at) VALUES('fictional-owner',0,1);
          INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
          ('fictional-owner','sms:fixture','sms','fixture SMS',1,0,'fixture-only',1);
          INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','allowed-chat','allowed-key','sms','sms','Fixture Sender',NULL,'approve',10,'direct','42','sms:fixture'),
          ('fictional-owner','ignored-chat','ignored-key','sms','sms','Ignored Sender',NULL,'approve',30,'direct','43','sms:fixture'),
          ('fictional-other','foreign-chat','foreign-key','sms','sms','Foreign Sender',NULL,'approve',30,'direct','44','sms:foreign');
          INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at) VALUES
          ('fictional-owner','sms','allowed-msg','allowed-chat','Fixture Sender','actual private fixture text','incoming',20),
          ('fictional-owner','sms','ineligible','allowed-chat','Fixture Sender','ineligible text','incoming',21),
          ('fictional-owner','sms','outgoing','allowed-chat','Fixture Sender','outgoing text','outgoing',22),
          ('fictional-owner','sms','ignored','ignored-chat','Ignored Sender','ignored text','incoming',23),
          ('fictional-other','sms','foreign','foreign-chat','Foreign Sender','foreign text','incoming',24);
          INSERT INTO workspace_chat_rules(user_id,conversation_id,action,reason) VALUES
          ('fictional-owner','allowed-chat','allow','fixture allow'),
          ('fictional-owner','ignored-chat','ignore','fixture ignore');
          INSERT INTO workspace_events(user_id,source,message_id,conversation_id,eligible) VALUES
          ('fictional-owner','sms','allowed-msg','allowed-chat',1),
          ('fictional-owner','sms','ineligible','allowed-chat',0),
          ('fictional-owner','sms','outgoing','allowed-chat',1),
          ('fictional-owner','sms','ignored','ignored-chat',1),
          ('fictional-other','sms','foreign','foreign-chat',1);
    ").unwrap();
        writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES('fixture-company-full','fictional-owner',?1,1,'personal','access','full_access')",
            [crate::private_token_digest::credential_digest("fictional-company-full").as_slice()]).unwrap();
        writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES('fixture-company-restricted','fictional-owner',?1,1,'personal','access','read_only')",
            [crate::private_token_digest::credential_digest("fictional-company-restricted").as_slice()]).unwrap();
    }).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup("fictional-company-fetch","").unwrap();
    let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let call=|tool:&str,arguments:Value,auth:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":tool,"arguments":arguments}}).to_string();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream) {Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
    };

    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let identity=|source:&str,account:&str,chat:&str,message:&str| URL_SAFE_NO_PAD.encode(json!([source,account,chat,message]).to_string());
    let fetch=|id:String|call("fetch",json!({"id":id}),"fictional-company-full");
    let id=identity("sms","sms:fixture","allowed-chat","allowed-msg");
    let normal=fetch(id.clone());
    assert_eq!(normal.status,200);
    let result=&normal.body["result"]["structuredContent"];
    assert_eq!(result["id"],id);
    assert_eq!(result["title"],"Fixture Sender");
    assert_eq!(result["text"],"actual private fixture text");
    assert_eq!(result["metadata"],json!({"source":"sms","received_at":20.0}));
    assert!(result.get("url").is_some());
    for id in [
        identity("sms","sms:fixture","allowed-chat","ineligible"),
        identity("sms","sms:fixture","allowed-chat","outgoing"),
        identity("sms","sms:fixture","ignored-chat","ignored"),
        identity("sms","sms:foreign","foreign-chat","foreign"),
        identity("sms","sms:foreign","allowed-chat","allowed-msg"),
        identity("whatsapp","sms:fixture","allowed-chat","allowed-msg"),
        identity("sms","sms:fixture","ignored-chat","allowed-msg"),
        "not-an-id".to_owned()
    ] { assert_eq!(fetch(id).body["result"]["structuredContent"],json!({"ok":false,"error":"not found"})); }
    assert_ne!(call("fetch",json!({"id":id}),"fictional-company-restricted").body["result"]["structuredContent"]["text"],"actual private fixture text");
    assert_ne!(call("fetch",json!({"id":id}),"fictional-company-fetch").body["result"]["structuredContent"]["text"],"actual private fixture text");
}
