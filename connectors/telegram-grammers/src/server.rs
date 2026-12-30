use crate::store::Config;
use serde_json::{json, Value};
use std::io::Read;
use tiny_http::{Header, Response, Server, StatusCode};
use std::sync::atomic::{AtomicBool,Ordering};
static STOP:AtomicBool=AtomicBool::new(false);
extern "C" fn stop(_:i32) { STOP.store(true,Ordering::Relaxed); }
fn claim(tx:rusqlite::Transaction<'_>,user:&str,account:&str,key:&str,intent:&str)->Result<Option<Option<String>>,rusqlite::Error> {
    use rusqlite::OptionalExtension;
    let prior:Option<(String,Option<String>)>=tx.query_row("SELECT intent,receipt FROM claims WHERE user=?1 AND account=?2 AND request=?3",rusqlite::params![user,account,key],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    if let Some((old,receipt))=prior { if old!=intent { return Err(rusqlite::Error::InvalidQuery) } return Ok(Some(receipt)) }
    tx.execute("INSERT INTO claims(user,account,request,intent) VALUES(?1,?2,?3,?4)",rusqlite::params![user,account,key,intent])?;
    tx.commit()?;
    Ok(None)
}

/// Forgets a claim whose message provably never reached Telegram, so that a
/// later attempt can send it.
fn release(db:&rusqlite::Connection,user:&str,account:&str,key:&str,intent:&str)->Result<(),rusqlite::Error> {
    db.execute("DELETE FROM claims WHERE user=?1 AND account=?2 AND request=?3 AND intent=?4 AND receipt IS NULL",rusqlite::params![user,account,key,intent]).map(|_| ())
}

fn not_submitted(id:&str)->Value {
    json!({"version":1,"request_id":id,"ok":false,"error":{"code":"not_found","effect":"none"}})
}

#[path = "button_prepare.rs"] mod button_prepare;
pub enum VerifiedOwner { Client(crate::native::RunningClient), Synthetic(crate::lifecycle::SyntheticRunner) }
impl VerifiedOwner {
    fn actor_finished(&self)->bool {
        match self { Self::Client(owner)=>owner.actor_finished(), Self::Synthetic(owner)=>owner.actor_finished() }
    }
    pub(crate) fn watchdog_requests(&self)->tokio::sync::mpsc::Sender<crate::lifecycle::Command> {
        match self { Self::Client(owner)=>owner.requests.clone(), Self::Synthetic(owner)=>owner.watchdog_requests() }
    }
    async fn shutdown(self)->Result<(),&'static str> {
        match self { Self::Client(owner)=>owner.shutdown().await, Self::Synthetic(owner)=>owner.shutdown().await }
    }
    async fn react(&self,config:&Config,id:&str,emoji:&str)->Result<(),&'static str> {
        let db=std::path::Path::new(&config.db);
        match self { Self::Client(owner)=>owner.react_stored(db,&config.user,&config.account,id,emoji).await, Self::Synthetic(owner)=>owner.react_stored(db,&config.user,&config.account,id,emoji).await }
    }
    async fn button_click(&self,config:&Config,id:&str,row:u32,column:u32,text:&str,data:Vec<u8>)->Result<String,&'static str> {
        let db=std::path::Path::new(&config.db);
        match self {
            Self::Client(owner)=>owner.button_click_stored(db,&config.user,&config.account,id,row,column,text,data).await,
            Self::Synthetic(owner)=>owner.button_click_stored(db,&config.user,&config.account,id,row,column,text,data).await,
        }
    }
    async fn download(&self,config:&Config,id:&str,index:usize)->Result<Value,&'static str> {
        let db=std::path::Path::new(&config.db);
        match self {
            Self::Client(owner)=>owner.download_stored(db,&config.user,&config.account,id,index).await,
            Self::Synthetic(owner)=>owner.download_stored(db,&config.user,&config.account,id,index).await,
        }
    }
    async fn history(&self,config:&Config,id:&str)->Result<Value,&'static str> {
        let db=std::path::Path::new(&config.db);
        match self {
            Self::Client(owner)=>owner.history_stored(db,&config.user,&config.account,id).await,
            Self::Synthetic(owner)=>owner.history_stored(db,&config.user,&config.account,id).await,
        }
    }
    async fn resolve_username(&self,account:&str,name:&str)->Result<Value,&'static str> {
        match self {
            Self::Client(owner)=>owner.resolve_username(account,name).await,
            Self::Synthetic(owner)=>owner.resolve_username(account,name).await,
        }
    }
    async fn history_page(&self,config:&Config,request:crate::history_page::PageRequest)->Result<Value,&'static str> {
        let db=std::path::Path::new(&config.db);
        match self {
            Self::Client(owner)=>owner.history_page(db,&config.user,request).await,
            Self::Synthetic(owner)=>owner.history_page(db,&config.user,request).await,
        }
    }
    async fn read(&self, config:&Config, id:&str)->Result<Value,&'static str> {
        let db=std::path::Path::new(&config.db);
        match self {
            Self::Client(owner) => owner.read_stored(db,&config.user,&config.account,id).await,
            Self::Synthetic(owner) => owner.read_stored(db,&config.user,&config.account,id).await,
        }
    }
}
/// Reuse the connector's durable claim journal for one exact ephemeral
/// typing action. A later pulse has a new request id; replaying an old
/// receipt must not refresh or cancel a current typing indicator.
fn typing_dispatch(
    config:&Config,id:&str,input:&Value,journal:&std::path::Path,
    invoke:impl FnOnce()->Result<Value,&'static str>,
)->Value{
    use std::os::unix::fs::{MetadataExt,PermissionsExt};
    let rejected=|code|json!({"version":1,"request_id":id,"ok":false,"error":{"code":code,"effect":"none"}});
    let unknown=||json!({"version":1,"request_id":id,"ok":false,"error":{"code":"unknown"}});
    let before=|code|match code {
        "invalid_request"=>rejected("invalid_request"),
        "forbidden"=>rejected("forbidden"),
        _=>not_submitted(id),
    };
    if let Err(code)=crate::typing::Intent::load(config,id,input){return before(code)}
    let active=match crate::typing::core_claim(config,id,input){Ok(active)=>active,Err(code)=>return before(code)};
    let Some(dir)=journal.parent() else {return not_submitted(id)};
    let Ok(meta)=std::fs::symlink_metadata(dir) else {return not_submitted(id)};
    if !meta.file_type().is_dir() || meta.permissions().mode()&0o777!=0o700
        || meta.uid()!=unsafe {libc_geteuid()} {return not_submitted(id)}
    if let Ok(meta)=std::fs::symlink_metadata(journal) {
        if !meta.file_type().is_file() || meta.nlink()!=1 || meta.permissions().mode()&0o777!=0o600
            || meta.uid()!=unsafe {libc_geteuid()} {return not_submitted(id)}
    }
    let Ok(mut db)=rusqlite::Connection::open(journal) else {return not_submitted(id)};
    if std::fs::set_permissions(journal,std::fs::Permissions::from_mode(0o600)).is_err()
        || db.execute_batch("PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS claims (user TEXT NOT NULL, account TEXT NOT NULL, request TEXT NOT NULL, intent TEXT NOT NULL, receipt TEXT, PRIMARY KEY(user,account,request));").is_err() {
        return not_submitted(id)
    }
    let key=format!("typing:{id}");
    let digest=crate::native::hash(&serde_json::to_vec(&json!(["typing",config.user,config.account,input])).unwrap());
    let accepted=|receipt:Value|json!({"version":1,"request_id":id,"ok":true,"effect":"accepted","result":receipt});
    let Ok(tx)=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) else {return not_submitted(id)};
    // The core accepted state can only return the previously persisted exact
    // connector receipt; it cannot create a new native attempt.
    if !active {
        use rusqlite::OptionalExtension;
        let prior:Option<(String,Option<String>)>=tx.query_row(
            "SELECT intent,receipt FROM claims WHERE user=?1 AND account=?2 AND request=?3",
            rusqlite::params![config.user,config.account,key],|r|Ok((r.get(0)?,r.get(1)?))).optional().unwrap_or(None);
        return match prior {
            Some((old,Some(receipt))) if old==digest=>serde_json::from_str(&receipt).map(accepted).unwrap_or_else(|_|unknown()),
            _=>unknown(),
        };
    }
    match claim(tx,&config.user,&config.account,&key,&digest) {
        Ok(Some(Some(receipt)))=>return serde_json::from_str(&receipt).map(accepted).unwrap_or_else(|_|unknown()),
        Ok(Some(None))=>return unknown(),
        Ok(None)=>(),
        Err(_)=>return unknown(),
    }
    let result=match invoke(){
        Ok(result)=>result,
        // These are typed pre-SetTyping refusals from the native actor.
        Err(code @ ("forbidden"|"invalid_request"|"unavailable"))=>{
            return if release(&db,&config.user,&config.account,&key,&digest).is_ok(){before(code)}else{unknown()};
        }
        Err(_)=>return unknown(),
    };
    if db.execute("UPDATE claims SET receipt=?1 WHERE user=?2 AND account=?3 AND request=?4 AND intent=?5",
        rusqlite::params![result.to_string(),config.user,config.account,key,digest]).ok()!=Some(1) {return unknown()}
    accepted(result)
}

pub(crate) fn execute(config: &Config, request: &Value, owner:Option<(&VerifiedOwner,&tokio::runtime::Runtime)>) -> Value {
    let id = request.get("request_id").and_then(Value::as_str).unwrap_or("");
    let error = |code| json!({"version":1,"request_id":id,"ok":false,"error":{"code":code}});
    if request.get("version") != Some(&json!(1)) || id.is_empty() { return error("invalid_request"); }
    if request.get("account_ref").and_then(Value::as_str) != Some(&config.account) { return error("forbidden"); }
    let op=request["operation"].as_str().unwrap_or("");
    if op=="read.ack" {
        let Some((owner @ VerifiedOwner::Client(_),runtime))=owner else {return error("unsupported_operation")};
        if !contact_resolution_ready(config) {return error("forbidden")}
        let scope=Config {db:config.db.clone(),user:config.user.clone(),account:config.account.clone(),token_file:String::new()};
        let (tx,rx)=tokio::sync::oneshot::channel();
        if owner.watchdog_requests().try_send(crate::lifecycle::Command::ReadAckStored(scope,request["input"].clone(),tx)).is_err() {
            return error("unavailable");
        }
        return match runtime.block_on(rx).unwrap_or(Err("unknown")) {
            Ok(result)=>json!({"version":1,"request_id":id,"ok":true,"effect":"accepted","result":result}),
            Err(code)=>error(code),
        };
    }
    if op=="typing" {
        let Some((owner @ VerifiedOwner::Client(_),runtime))=owner else {
            return json!({"version":1,"request_id":id,"ok":false,"error":{"code":"unsupported_operation","effect":"none"}});
        };
        if !typing_ready(config) {
            return json!({"version":1,"request_id":id,"ok":false,"error":{"code":"unsupported_operation","effect":"none"}});
        }
        let Some(dir)=std::env::var_os("USERIO_CONNECTOR_REACT_JOURNAL_DIR") else {return not_submitted(id)};
        let journal=std::path::Path::new(&dir).join("reaction-claims.sqlite");
        return typing_dispatch(config,id,&request["input"],&journal,|| {
            let scope=Config {db:config.db.clone(),user:config.user.clone(),account:config.account.clone(),token_file:String::new()};
            let (tx,rx)=tokio::sync::oneshot::channel();
            owner.watchdog_requests().try_send(crate::lifecycle::Command::TypingStored(scope,id.into(),request["input"].clone(),tx))
                .map_err(|_|"unavailable")?;
            // A dropped response after queue admission may already have
            // invoked SetTyping. Never convert it into pre-submission refusal.
            runtime.block_on(rx).unwrap_or(Err("unknown"))
        });
    }

    if op == "group_create" {
        let Some((owner,runtime))=owner.filter(|(owner,_)| group_create_owner(owner)) else {
            return error("unsupported_operation");
        };
        if !group_create_ready(config) { return error("forbidden"); }
        let mut input=request["input"].clone();
        if !input.is_object() { return error("invalid_request"); }
        input["request_id"]=json!(id);
        let scope=Config{db:config.db.clone(),user:config.user.clone(),account:config.account.clone(),token_file:String::new()};
        let (tx,rx)=tokio::sync::oneshot::channel();
        if owner.watchdog_requests().try_send(crate::lifecycle::Command::GroupCreate(scope,input,tx)).is_err() {
            return error("unavailable");
        }
        return match runtime.block_on(rx).unwrap_or_else(|_| Err("unknown".into())) {
            Ok(result)=>json!({"version":1,"request_id":id,"ok":true,"effect":"accepted","result":result}),
            Err(failure) if failure.no_effect => {
                let mut details = json!({"code":failure.code,"effect":"none"});
                if let Some(name) = failure.rpc_error { details["rpc_error"] = json!(name); }
                json!({"version":1,"request_id":id,"ok":false,"error":details})
            }
            Err(failure)=>error(failure.code),
        };
    }
    if op == "forum_topics.list" || op == "forum_topics.create" {
        let owner=owner.filter(|(owner,_)| forum_owner(owner));
        let ready=contact_resolution_ready(config) && (op == "forum_topics.list" || group_create_ready(config));
        return crate::forum_http::execute(config,id,op,&request["input"],owner,ready);
    }
    if op == "contact.resolve" {
        let Some((owner,runtime))=owner else { return error("unsupported_operation"); };
        if !contact_resolution_ready(config) { return error("forbidden"); }
        let name=match crate::contact_resolve::username(&request["input"]) {
            Ok(name)=>name, Err(code)=>return error(code),
        };
        return match runtime.block_on(owner.resolve_username(&config.account,&name)) {
            Ok(result)=>json!({"version":1,"request_id":id,"ok":true,"result":result}),
            Err(code)=>error(code),
        };
    }
    if op == "history.refresh" {
        let Some((owner,runtime))=owner else { return error("unsupported_operation"); };
        let Some(chat)=request["input"]["conversation_id"].as_str() else { return error("invalid_request"); };
        let reference=match config.scoped_conversation(chat) {
            Ok(Some(reference))=>reference,
            Ok(None)=>return error("forbidden"),
            Err(_)=>return error("unavailable"),
        };
        let parsed=match crate::history_page::PageRequest::parse(&config.account,&reference.peer_id,&request["input"]) {
            Ok(page)=>page, Err(code)=>return error(code),
        };
        return match runtime.block_on(owner.history_page(config,parsed)) {
            Ok(result)=>json!({"version":1,"request_id":id,"ok":true,"result":result}),
            Err(code)=>error(code),
        };
    }
    let post=|| {
        let Some((VerifiedOwner::Client(client),runtime))=owner else {return error("unsupported_operation")};
        if !reply_ready(config) {return error("forbidden")}
        let scope=Config{db:config.db.clone(),user:config.user.clone(),account:config.account.clone(),token_file:String::new()};
        let (tx,rx)=tokio::sync::oneshot::channel();
        let mut input=request["input"].clone();
        if !input.is_object() {return error("invalid_request")}
        input["op"]=request["operation"].clone(); input["request_id"]=json!(id);
        if client.requests.try_send(crate::lifecycle::Command::Post(scope,input,tx)).is_err(){return error("unavailable")}
        return match runtime.block_on(rx).unwrap_or(Err("unknown")) {
            Ok(result)=>json!({"version":1,"request_id":id,"ok":true,"effect":"accepted","result":result}),
            Err("invalid_request")=>json!({"version":1,"request_id":id,"ok":false,"error":{"code":"invalid_request","effect":"none"}}),
            Err("not_submitted")=>not_submitted(id),
            Err(code)=>error(code)
        }
    };
    if matches!(op,"scheduled_list"|"scheduled_edit"|"scheduled_cancel") {return post()}
    if matches!(op,"reply"|"schedule"|"media_send") {
        let Some((owner,runtime))=owner else { return error("unsupported_operation") };
        if matches!(owner,VerifiedOwner::Synthetic(_)) && std::env::var("USERIO_TEST_DRAFT").ok().as_deref()!=Some("1") { return error("unsupported_operation") }
        if matches!(owner,VerifiedOwner::Client(_)) && !reply_ready(config) { return error("forbidden") }
        let input=&request["input"];
        if op!="reply" && !input["reply_to"].is_null() { return json!({"version":1,"request_id":id,"ok":false,"error":{"code":"invalid_request","effect":"none","message":"reply anchors are supported only for reply"}}) }
        let Some((draft,generation))=id.rsplit_once(':') else { return error("invalid_request") };
        let Some(chat)=input["conversation_id"].as_str() else { return error("invalid_request") };
        let Some(files)=input["attachments"].as_array() else {return error("invalid_request")};
        let Some(text)=input["text"].as_str().filter(|s| (!s.is_empty() || !files.is_empty()) && s.chars().count()<=4096) else { return error("invalid_request") };
        if input["kind"]!="draft" || (op=="reply" && !files.is_empty()) { return error("invalid_request") }
        let anchor=if input["reply_to"].is_null() {serde_json::Value::Null} else {
            let anchor=&input["reply_to"];
            if anchor["message_ref"].as_str().is_none_or(str::is_empty)
                || anchor["expected_text"].as_str().is_none_or(str::is_empty)
                || !(anchor["thread_ref"].is_null() || anchor["thread_ref"].as_str().is_some_and(|s|!s.is_empty())) {
                return json!({"version":1,"request_id":id,"ok":false,"error":{"code":"invalid_request","effect":"none","message":"reply refused: anchor must identify a message, expected text, and optional thread"}});
            }
            anchor.clone()
        };
        let Ok(Some(reference))=config.scoped_conversation(chat) else { return error("forbidden") };
        if input["peer_ref"]!=reference.peer_id { return error("forbidden") }
        let Ok(conn)=rusqlite::Connection::open_with_flags(&config.db,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else { return error("unavailable") };
        let valid:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM drafts d JOIN conversations c ON c.user_id=d.user_id AND c.id=d.conversation_id JOIN provider_accounts a ON a.user_id=c.user_id AND a.id=c.account_ref WHERE d.user_id=?1 AND d.id=?2 AND d.conversation_id=?3 AND d.body=?4 AND ((d.status='sending' AND d.delivery_state='claimed') OR d.status='approved') AND d.delivery_attempt_generation=?5 AND a.id=?6 AND a.enabled=1 AND a.can_reply=1)",rusqlite::params![config.user,draft,chat,text,generation.parse::<i64>().unwrap_or(-1),config.account],|r|r.get(0)).unwrap_or(false);
        if !valid { return error("forbidden") }
        if op=="reply" && conn.query_row("SELECT schedule_date IS NOT NULL OR media_ids!='[]' FROM drafts WHERE user_id=? AND id=?",rusqlite::params![config.user,draft],|r|r.get::<_,bool>(0)).unwrap_or(false) {return error("forbidden")}
        let Some(dir)=std::env::var_os("USERIO_CONNECTOR_REACT_JOURNAL_DIR") else { return error("unavailable") };
        use std::os::unix::fs::{MetadataExt,PermissionsExt};
        let Ok(m)=std::fs::symlink_metadata(&dir) else { return error("unavailable") };
        if !m.file_type().is_dir() || m.permissions().mode()&0o077!=0 { return error("unavailable") }
        let path=std::path::Path::new(&dir).join("reaction-claims.sqlite");
        if let Ok(m)=std::fs::symlink_metadata(&path) { if !m.file_type().is_file() || m.nlink()!=1 || m.permissions().mode()&0o077!=0 { return error("unavailable") } }
        let Ok(mut db)=rusqlite::Connection::open(&path) else { return error("unavailable") };
        if std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).is_err() || db.execute_batch("PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS claims (user TEXT NOT NULL, account TEXT NOT NULL, request TEXT NOT NULL, intent TEXT NOT NULL, receipt TEXT, PRIMARY KEY(user,account,request));").is_err() { return error("unavailable") }
        let intent=if op=="reply" && !anchor.is_null() {json!(["draft",config.user,config.account,chat,reference.peer_id,text,anchor])} else if op=="reply" {json!(["draft",config.user,config.account,chat,reference.peer_id,text])} else {json!([op,config.user,config.account,input])};
        let digest=crate::native::hash(&serde_json::to_vec(&intent).unwrap());
        let success=|receipt:String|json!({"version":1,"request_id":id,"ok":true,"result":{"status":if op=="schedule"{"scheduled"}else{"sent"},"peer_ref":reference.peer_id,"message_ref":receipt}});
        let key=format!("draft:{id}");
        let Ok(tx)=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) else { return error("unavailable") };
        let active:bool=conn.query_row("SELECT status='sending' AND delivery_state='claimed' FROM drafts WHERE user_id=?1 AND id=?2",rusqlite::params![config.user,draft],|r|r.get(0)).unwrap_or(false);
        if !active {
            use rusqlite::OptionalExtension;
            let prior:Option<(String,Option<String>)>=tx.query_row("SELECT intent,receipt FROM claims WHERE user=?1 AND account=?2 AND request=?3",rusqlite::params![config.user,config.account,key],|r|Ok((r.get(0)?,r.get(1)?))).optional().unwrap_or(None);
            return match prior { Some((old,Some(receipt))) if old==digest=>success(receipt), _=>error("forbidden") };
        }
        match claim(tx,&config.user,&config.account,&key,&digest) { Ok(Some(Some(receipt)))=>return success(receipt), Ok(Some(None))=>return error("unknown"), Ok(None)=>(), Err(_)=>return error("unavailable") }
        let hash=crate::native::hash(key.as_bytes()); let random=i64::from_str_radix(&hash[..15],16).unwrap_or(1);
        let receipt=if op!="reply" {
            let response=post();
            let Some(receipt)=response["result"]["message_ref"].as_str() else {
                if response["error"]["effect"]=="none" && release(&db,&config.user,&config.account,&key,&digest).is_err() { return error("unknown") }
                return response
            };
            Ok(receipt.to_owned())
        } else {match owner {
            VerifiedOwner::Client(owner)=>runtime.block_on(owner.draft_stored(std::path::Path::new(&config.db),&config.user,&config.account,chat,text,random,anchor.clone())),
            VerifiedOwner::Synthetic(owner)=>runtime.block_on(owner.draft_stored(std::path::Path::new(&config.db),&config.user,&config.account,chat,text,random,anchor.clone())),
        }};
        if receipt==Err("reply_anchor_mismatch") {
            return if release(&db,&config.user,&config.account,&key,&digest).is_ok() {
                json!({"version":1,"request_id":id,"ok":false,"error":{"code":"invalid_request","effect":"none","message":"reply refused: quoted message text changed before delivery"}})
            } else { error("unknown") };
        }
        if receipt==Err("not_submitted") {
            return if release(&db,&config.user,&config.account,&key,&digest).is_ok() { not_submitted(id) } else { error("unknown") };
        }
        let Ok(receipt)=receipt else { return error("unknown") };
        if db.execute("UPDATE claims SET receipt=?1 WHERE user=?2 AND account=?3 AND request=?4 AND intent=?5",rusqlite::params![receipt,config.user,config.account,key,digest]).ok()!=Some(1) { return error("unknown") }
        return success(receipt);
    }
    if request["operation"]=="react" {
        let Some((owner,runtime))=owner else { return error("unsupported_operation") };
        if !matches!(owner,VerifiedOwner::Synthetic(_)) || std::env::var("USERIO_CONNECTOR_ENABLE_REACT").ok().as_deref()!=Some("1") { return error("unsupported_operation") }
        let e=&request["input"];
        let Some(mid)=e["source_message_id"].as_str() else { return error("invalid_request") };
        let Some(emoji)=e["payload"]["emoji"].as_str().filter(|s| !s.is_empty() && s.chars().count()<=16) else { return error("invalid_request") };
        if id.len()<16 || id.len()>128 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b":_-".contains(&b)) || e["request_id"]!=id || e["user_id"]!=config.user || e["account_ref"]!=config.account || e["channel"]!="telegram" || e["action"]!="react" { return error("forbidden") }
        let Ok(Some(reference))=config.scoped_message(mid) else { return error("forbidden") };
        let prefix=format!("{}|{}:",config.account,reference.peer_id); let legacy=format!("{}:",reference.peer_id);
        let Some(raw)=mid.strip_prefix(&prefix).or_else(||mid.strip_prefix(&legacy)) else { return error("forbidden") };
        if raw.parse::<i32>().ok().filter(|v| *v>0).is_none() || e["source_provider_message_id"]!=raw || e["conversation_id"]!=reference.conversation_id || e["peer_id"]!=reference.peer_id { return error("forbidden") }
        let Some(dir)=std::env::var_os("USERIO_CONNECTOR_REACT_JOURNAL_DIR") else { return error("unavailable") };
        use std::os::unix::fs::{MetadataExt,PermissionsExt};
        let Ok(metadata)=std::fs::symlink_metadata(&dir) else { return error("unavailable") };
        if !metadata.file_type().is_dir() || metadata.permissions().mode()&0o077!=0 { return error("unavailable") }
        let journal=std::path::Path::new(&dir).join("reaction-claims.sqlite");
        if let Ok(m)=std::fs::symlink_metadata(&journal) { if !m.file_type().is_file() || m.nlink()!=1 || m.permissions().mode()&0o077!=0 { return error("unavailable") } }
        let digest=crate::native::hash(&serde_json::to_vec(&json!([config.user,config.account,reference.conversation_id,reference.peer_id,mid,emoji])).unwrap());
        let Ok(mut db)=rusqlite::Connection::open(&journal) else { return error("unavailable") };
        if std::fs::set_permissions(&journal,std::fs::Permissions::from_mode(0o600)).is_err() { return error("unavailable") }
        if db.execute_batch("PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS claims (user TEXT NOT NULL, account TEXT NOT NULL, request TEXT NOT NULL, intent TEXT NOT NULL, receipt TEXT, PRIMARY KEY(user,account,request));").is_err() { return error("unavailable") }
        let Ok(tx)=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) else { return error("unavailable") };
        use rusqlite::OptionalExtension;
        let prior:Result<Option<(String,Option<String>)>,_>=tx.query_row("SELECT intent,receipt FROM claims WHERE user=?1 AND account=?2 AND request=?3",rusqlite::params![config.user,config.account,id],|r| Ok((r.get(0)?,r.get(1)?))).optional();
        match prior {
            Ok(Some((old,receipt))) if old==digest => return match receipt { Some(receipt)=>json!({"version":1,"request_id":id,"ok":true,"effect":"accepted","result":{"account_ref":config.account,"peer_id":reference.peer_id,"receipt":receipt}}), None=>error("unknown") },
            Ok(Some(_))=>return error("forbidden"),
            Ok(None)=>(), Err(_)=>return error("unavailable"),
        }
        if tx.execute("INSERT INTO claims(user,account,request,intent) VALUES(?1,?2,?3,?4)",rusqlite::params![config.user,config.account,id,digest]).is_err() || tx.commit().is_err() { return error("unavailable") }
        if runtime.block_on(owner.react(config,mid,emoji)).is_err() { return error("unknown") }
        let receipt=format!("telegram-reaction:{id}");
        if db.execute("UPDATE claims SET receipt=?1 WHERE user=?2 AND account=?3 AND request=?4 AND intent=?5",rusqlite::params![receipt,config.user,config.account,id,digest]).ok()!=Some(1) { return error("unknown") }
        return json!({"version":1,"request_id":id,"ok":true,"effect":"accepted","result":{"account_ref":config.account,"peer_id":reference.peer_id,"receipt":receipt}});
    }
    if request["operation"]=="button_click" {
        let Some((owner,runtime))=owner else {return error("unsupported_operation")};
        if let Err(code)=button_prepare::owner_ready(config,owner) {return error(code)}
        let input=&request["input"];
        let Some(mid)=input["source_message_id"].as_str() else {return error("invalid_request")};
        let Some(row)=input["payload"]["row"].as_u64().and_then(|v|u32::try_from(v).ok()).filter(|v|*v<=99) else {return error("invalid_request")};
        let Some(column)=input["payload"]["column"].as_u64().and_then(|v|u32::try_from(v).ok()).filter(|v|*v<=99) else {return error("invalid_request")};
        let Some(text)=input["payload"]["button_text"].as_str().filter(|s|!s.trim().is_empty()&&s.chars().count()<=256) else {return error("invalid_request")};
        use base64::Engine;
        let Some(encoded)=input["payload"]["callback_data_base64"].as_str() else {return error("invalid_request")};
        let Ok(data)=base64::engine::general_purpose::STANDARD.decode(encoded) else {return error("invalid_request")};
        if data.is_empty() || data.len()>64 || base64::engine::general_purpose::STANDARD.encode(&data)!=encoded {return error("invalid_request")}
        if id.len()<16 || id.len()>128 || !id.bytes().all(|b|b.is_ascii_alphanumeric()||b":_-".contains(&b))
            || input["request_id"]!=id || input["user_id"]!=config.user || input["account_ref"]!=config.account
            || input["channel"]!="telegram" || input["action"]!="button_click" {return error("forbidden")}
        let Ok(Some(reference))=config.scoped_message(mid) else {return error("forbidden")};
        let prefix=format!("{}|{}:",config.account,reference.peer_id); let legacy=format!("{}:",reference.peer_id);
        let Some(raw)=mid.strip_prefix(&prefix).or_else(||mid.strip_prefix(&legacy)) else {return error("forbidden")};
        if raw.parse::<i32>().ok().filter(|v|*v>0).is_none() || input["source_provider_message_id"]!=raw
            || input["conversation_id"]!=reference.conversation_id || input["peer_id"]!=reference.peer_id {return error("forbidden")}
        let Some(dir)=std::env::var_os("USERIO_CONNECTOR_REACT_JOURNAL_DIR") else {return error("unavailable")};
        use std::os::unix::fs::{MetadataExt,PermissionsExt};
        let Ok(metadata)=std::fs::symlink_metadata(&dir) else {return error("unavailable")};
        if !metadata.file_type().is_dir() || metadata.permissions().mode()&0o077!=0 {return error("unavailable")}
        let journal=std::path::Path::new(&dir).join("reaction-claims.sqlite");
        if let Ok(m)=std::fs::symlink_metadata(&journal) {if !m.file_type().is_file()||m.nlink()!=1||m.permissions().mode()&0o077!=0{return error("unavailable")}}
        let digest=crate::native::hash(&serde_json::to_vec(&json!([config.user,config.account,reference.conversation_id,reference.peer_id,mid,row,column,text,encoded])).unwrap());
        let Ok(mut db)=rusqlite::Connection::open(&journal) else {return error("unavailable")};
        if std::fs::set_permissions(&journal,std::fs::Permissions::from_mode(0o600)).is_err()
            || db.execute_batch("PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS claims (user TEXT NOT NULL, account TEXT NOT NULL, request TEXT NOT NULL, intent TEXT NOT NULL, receipt TEXT, PRIMARY KEY(user,account,request));").is_err() {return error("unavailable")}
        let Ok(tx)=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) else {return error("unavailable")};
        use rusqlite::OptionalExtension;
        let prior:Result<Option<(String,Option<String>)>,_>=tx.query_row("SELECT intent,receipt FROM claims WHERE user=?1 AND account=?2 AND request=?3",rusqlite::params![config.user,config.account,id],|r|Ok((r.get(0)?,r.get(1)?))).optional();
        match prior {
            Ok(Some((old,Some(receipt)))) if old==digest=>return json!({"version":1,"request_id":id,"ok":true,"effect":"accepted","result":{"account_ref":config.account,"peer_id":reference.peer_id,"receipt":receipt}}),
            Ok(Some(_))=>return error("unknown"), Ok(None)=>(), Err(_)=>return error("unavailable"),
        }
        if tx.execute("INSERT INTO claims(user,account,request,intent) VALUES(?1,?2,?3,?4)",rusqlite::params![config.user,config.account,id,digest]).is_err()||tx.commit().is_err(){return error("unavailable")}
         let receipt=match runtime.block_on(owner.button_click(config,mid,row,column,text,data)) {
             Ok(receipt)=>receipt,
             Err("scope forbidden")|Err("forbidden") => {
                 if release(&db,&config.user,&config.account,&id,&digest).is_ok() { return json!({"version":1,"request_id":id,"ok":false,"error":{"code":"forbidden","effect":"none"}}); }
                 return error("unknown")
             },
             Err(_)=>return error("unknown")
         };
        if db.execute("UPDATE claims SET receipt=?1 WHERE user=?2 AND account=?3 AND request=?4 AND intent=?5",rusqlite::params![receipt,config.user,config.account,id,digest]).ok()!=Some(1){return error("unknown")}
        return json!({"version":1,"request_id":id,"ok":true,"effect":"accepted","result":{"account_ref":config.account,"peer_id":reference.peer_id,"receipt":receipt}});
    }
    if request.get("operation").and_then(Value::as_str)==Some("download") {
        let Some((owner,runtime))=owner else { return error("unsupported_operation") };
        let input=&request["input"]; let source=&input["message"]["source"];
        let Some(message_id)=source["message_id"].as_str() else { return error("invalid_request") };
        let Some(index)=input["attachment_index"].as_u64().and_then(|n| usize::try_from(n).ok()).filter(|n| *n==0) else { return error("invalid_request") };
        let Ok(Some(reference))=config.scoped_message(message_id) else { return error("forbidden") };
        let prefix=format!("{}|{}:",config.account,reference.peer_id);
        let legacy=format!("{}:",reference.peer_id);
        let raw=message_id.strip_prefix(&prefix).or_else(||message_id.strip_prefix(&legacy)).unwrap_or(message_id);
        if source["account_ref"]!=config.account || source["channel"]!="telegram" || source["conversation_id"]!=reference.conversation_id || source["peer_id"]!=reference.peer_id || source["provider_message_id"]!=raw { return error("forbidden"); }
        let Ok(data)=runtime.block_on(owner.download(config,message_id,index)) else { return error("unavailable") };
        return json!({"version":1,"request_id":id,"ok":true,"effect":"accepted","result":data});
    }
    if request.get("operation").and_then(Value::as_str) != Some("channels.read") { return error("unsupported_operation"); }
    let Some(input) = request.get("input").and_then(Value::as_object) else { return error("invalid_request") };
    if input.len() != 1 || !input.iter().all(|(key, value)|
        (key == "chat_id" || key == "message_id") && value.as_str().is_some_and(|s| !s.is_empty())) {
        return error("invalid_request");
    }
    let Ok(mut result) = config.read(&Value::Object(input.clone())) else { return error("unavailable") };
    if let Some(code) = result.get("error").and_then(Value::as_str) { return json!({"version":1,"request_id":id,"ok":false,"error":{"code":code}}); }
    if let (Some((owner,runtime)),Some(message_id)) = (owner,input.get("message_id").and_then(Value::as_str)) {
        let Ok(native)=runtime.block_on(owner.read(config,message_id)) else { return error("unavailable") };
        let message=&mut result["message"];
        crate::provider::overlay(message, &native);
    }
    if let (Some((owner,runtime)),Some(chat_id)) = (owner,input.get("chat_id").and_then(Value::as_str)) {
        let Ok(native)=runtime.block_on(owner.history(config,chat_id)) else { return error("unavailable") };
        let Some(items)=native["messages"].as_array() else { return error("unavailable") };
        let peer=result["chat"]["peer_id"].as_str().unwrap_or("");
        let prefix=format!("{}|{}:",config.account,peer);
        let Some(stored)=result["chat"]["messages"].as_array() else { return error("unavailable") };
        let mut projected=Vec::new();
        for item in items {
            let Some(id)=item["message_id"].as_str() else { return error("unavailable") };
            let full=format!("{prefix}{id}");
            let mut message=stored.iter().find(|m| m["message_id"]==full).cloned()
                .unwrap_or_else(|| json!({"source":"telegram","message_id":full,"sender":peer,"author":peer,"body":"","received_at":0}));
            crate::provider::overlay(&mut message, item);
            if message["direction"].is_null() {
                message["direction"]=json!(if item["outgoing"].as_bool().unwrap_or(false) {"outgoing"} else {"incoming"});
            }
            projected.push(message);
        }
        projected.reverse();
        result["chat"]["messages"]=json!(projected);
    }
    json!({"version":1,"request_id":id,"ok":true,"result":result})
}


pub(crate) fn inbound_binding(config:&Config) -> Result<Option<crate::native::IncomingTarget>, Box<dyn std::error::Error + Send + Sync>> {
    if let Some(raw)=std::env::var_os("USERIO_CONNECTOR_INBOUND_BINDING") {
        let value:serde_json::Value=serde_json::from_str(raw.to_str().ok_or("invalid inbound binding")?)?;
        let object=value.as_object().ok_or("invalid inbound binding")?;
        let text=|key:&str| object[key].as_str().unwrap_or("");
        // Two forms: one bound room, or the whole account (the core names the room).
        let room=object.len()==5 && ["peer_id","conversation_id"].iter().all(|key| !text(key).is_empty());
        if object.len()!=if room {5} else {3} || ["account_ref","port","token_file"].iter().any(|key| text(key).is_empty())
            || text("account_ref")!=config.account || text("port").parse::<u16>().ok().filter(|v|*v>0).is_none() || (room && text("peer_id").parse::<i64>().is_err()) { return Err("invalid inbound binding".into()); }
        let ingress=std::fs::read_to_string(text("token_file")).map_err(|_| "inbound credential unavailable")?;
        let connector=std::fs::read_to_string(&config.token_file).map_err(|_| "connector credential unavailable")?;
        if ingress.trim().is_empty() || ingress.trim().chars().any(char::is_whitespace) || ingress.trim()==connector.trim() { return Err("invalid inbound credential".into()); }
        if !room { return Ok(Some(crate::native::IncomingTarget::new(None,None,text("port"),text("token_file")))); }
        let scope=config.scoped_conversation(text("conversation_id"))?.ok_or("inbound scope unavailable")?;
        if scope.peer_id!=text("peer_id") { return Err("invalid inbound scope".into()); }
        return Ok(Some(crate::native::IncomingTarget::new(Some(text("peer_id")),Some(text("conversation_id")),text("port"),text("token_file"))));
    }
    Ok(None)
}
pub fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let started=std::time::Instant::now();
    let config = Config::from_environment()?;
    let inbound=inbound_binding(&config)?;
    let address: std::net::SocketAddr = std::env::var("USERIO_CONNECTOR_ADDR")?.parse()?;
    if !address.ip().is_loopback() { return Err("connector requires loopback; use a trusted TLS proxy".into()); }
    let owner_enabled=match std::env::var("USERIO_CONNECTOR_VERIFIED_OWNER") {
        Err(std::env::VarError::NotPresent)=>false,
        Ok(value) if value=="1"=>true,
        _=>return Err("invalid verified owner binding".into()),
    };
    if !owner_enabled { if inbound.is_some() { return Err("inbound requires verified owner".into()); } return serve(Server::http(address)?,config,None); }
    let minimum=crate::watchdog::MINIMUM_FAILURE_UPTIME;
    // Local configuration, session identity and listen-port refusals occur
    // before any provider connection. Keep their original immediate failure.
    let (directory,profile)=owner_environment()?;
    let runtime=tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let path=directory.join(format!("confirmed-{}.sqlite",crate::native::hash(config.account.as_bytes())));
    let prepared=runtime.block_on(crate::native::PreparedClient::resume(&profile,&directory,&config.account,&path))?;
    let mut server=Some(Server::http(address)?);
    let generation_fence=prepared.generation_fence();
    // The existing startup verification is a single attempt. A confirmed
    // failure closes this unserving socket before bounded native teardown;
    // never reopen ownership or carry the listener into the lifetime delay.
    let client=match runtime.block_on(prepared.start_verified_inbound_with_failure(inbound,||drop(server.take()))) {
        Ok(value)=>value,
        Err(_)=>{
            drop(server.take());
            retire_failed_generation(Some(runtime),Some(generation_fence),started,minimum,"verified_initial_connection_failed")
        },
    };
    let result=serve_composed(server.take().expect("successful verification retains listener"),config,&runtime,VerifiedOwner::Client(client));
    finish_verified_runtime(result,runtime,generation_fence,started,minimum)
}

pub(crate) fn owner_environment()->Result<(std::path::PathBuf,opentele2_core::api::ApiProfile),Box<dyn std::error::Error + Send + Sync>> {
    let directory=std::path::PathBuf::from(std::env::var("USERIO_CONNECTOR_SESSION_DIR")?);
    use std::os::unix::fs::PermissionsExt;
    let metadata=std::fs::symlink_metadata(&directory)?;
    if !metadata.file_type().is_dir() || metadata.permissions().mode()&0o077!=0 { return Err("session directory unsafe".into()); }
    let api_id:i32=std::env::var("USERIO_CONNECTOR_API_ID")?.parse()?;
    let hash_path=std::env::var("USERIO_CONNECTOR_API_HASH_FILE")?;
    let metadata=std::fs::symlink_metadata(&hash_path)?;
    if !metadata.file_type().is_file() || metadata.permissions().mode()&0o077!=0 { return Err("application secret file unsafe".into()); }
    let api_hash=std::fs::read_to_string(hash_path)?.trim().to_string();
    if api_id<=0 || api_hash.is_empty() || api_hash.chars().any(char::is_whitespace) { return Err("application configuration invalid".into()); }
    let profile=opentele2_core::api::ApiProfile { api_id,api_hash,device_model:"UserIO".into(),system_version:"Linux".into(),app_version:"UserIO".into(),lang_code:"en".into(),system_lang_code:"en".into(),lang_pack:String::new() };
    Ok((directory,profile))
}
pub fn serve_composed(server:Server,config:Config,runtime:&tokio::runtime::Runtime,owner:VerifiedOwner)->Result<(),Box<dyn std::error::Error + Send + Sync>> {
    let result=serve(server,config,Some((&owner,runtime)));
    if crate::watchdog::failure(&result).is_some() {
        // The HTTP listener is already dropped and its sole admitted handler
        // has completed. Quit this generation, not a concurrent replacement.
        // A detached inbound consumer must not stall process-level failure.
        let _=runtime.block_on(async move {
            tokio::time::timeout(std::time::Duration::from_secs(3),owner.shutdown()).await
        });
        return result;
    }
    runtime.block_on(owner.shutdown())?;
    result
}

/// Only the owning executable calls this (the synthetic process fixture uses
/// the same path). For watchdog failure, bound runtime teardown and keep the
/// account/auth-key fence pinned until the OS terminates the entire process.
pub fn finish_verified_runtime(
    result:Result<(),Box<dyn std::error::Error+Send+Sync>>,
    runtime:tokio::runtime::Runtime,
    generation_fence:std::sync::Arc<crate::native::OwnershipGuard>,
    started:std::time::Instant,
    minimum:std::time::Duration,
)->Result<(),Box<dyn std::error::Error+Send+Sync>> {
    if let Some(failure)=crate::watchdog::failure(&result) {
        retire_failed_generation(Some(runtime),Some(generation_fence),started,minimum,failure.reason());
    }
    drop(runtime);
    drop(generation_fence);
    result
}

/// Executable boundary: no serving listener remains and no new actor is
/// admitted. The real startup path and the synthetic failure process use
/// exactly this retirement. Bound runtime teardown, then preserve any
/// existing ownership fence during the remaining minimum process lifetime.
/// No destructors run on exit; the OS releases any pinned generation.
pub fn retire_failed_generation(
    runtime:Option<tokio::runtime::Runtime>,
    generation_fence:Option<std::sync::Arc<crate::native::OwnershipGuard>>,
    started:std::time::Instant,
    minimum:std::time::Duration,
    reason:&'static str,
)->! {
    install_stop_signals();
    eprintln!("Telegram verified provider failure: {reason}; process retirement, no mutation replay");
    if let Some(runtime)=runtime {
        runtime.shutdown_timeout(std::time::Duration::from_secs(5));
    }
    // This is outside the HTTP handler and server loop. Sleep only as long
    // as this failed process needs to avoid spending the supervisor's restart
    // budget; an explicit SIGTERM/INT interrupts the delay.
    while !STOP.load(Ordering::Relaxed) {
        let remaining=crate::watchdog::failure_wait(minimum,started.elapsed());
        if remaining.is_zero() { break; }
        std::thread::sleep(remaining.min(std::time::Duration::from_millis(100)));
    }
    let _fence_until_process_exit=generation_fence;
    std::process::exit(if STOP.load(Ordering::Relaxed) {0} else {1});
}
fn install_stop_signals() {
    unsafe { unsafe extern "C" { fn signal(sig:i32,handler:extern "C" fn(i32))->usize; } signal(2,stop); signal(15,stop); }
}
pub fn serve(server:Server,config:Config,owner:Option<(&VerifiedOwner,&tokio::runtime::Runtime)>)->Result<(),Box<dyn std::error::Error + Send + Sync>> {
    install_stop_signals();
    let mut watch=owner.and_then(|(owner,_)| {
        // The shortened clock is exclusively for the disposable Synthetic
        // owner; the real Rust connector never accepts a test policy.
        let fixture=matches!(owner,VerifiedOwner::Synthetic(_)) && std::env::var_os("USERIO_TEST_WATCH_STATE").is_some();
        (fixture || matches!(owner,VerifiedOwner::Client(_))).then(||crate::watchdog::Watch::new(fixture,std::time::Instant::now()))
    });
    let mut admission=crate::watchdog::AdmissionFence::new();
    println!("{}", server.server_addr());
    while !STOP.load(Ordering::Relaxed) {
        if let (Some((owner,_)),Some(watch))=(owner,watch.as_mut()) {
            if owner.actor_finished() {
                watch.observe(crate::watchdog::Observation::ActorFinished,admission.idle(),std::time::Instant::now())?;
            }
        }
        let Some(request)=server.recv_timeout(std::time::Duration::from_millis(200))? else {
            if STOP.load(Ordering::Relaxed) { break; }
            // Do not compete with a queued/active HTTP handler. In particular,
            // never stop an admitted write; its own receipt/UNKNOWN path wins.
            if let (Some((owner,runtime)),Some(watch))=(owner,watch.as_mut()) {
                if watch.due(admission.idle(),std::time::Instant::now()) {
                    let observed=runtime.block_on(crate::watchdog::request(&owner.watchdog_requests(),watch.budget()));
                    if STOP.load(Ordering::Relaxed) { break; }
                    watch.observe(observed,admission.idle(),std::time::Instant::now())?;
                }
            }
            continue;
        };
        admission.handle(||handle_request(request,&config,owner));
    }
    Ok(())
}

fn group_create_owner(owner:&VerifiedOwner)->bool {
    matches!(owner,VerifiedOwner::Client(_)) ||
        matches!(owner,VerifiedOwner::Synthetic(_)) && std::env::var_os("USERIO_TEST_GROUP_CREATE").is_some()
}

pub(crate) fn forum_owner(owner:&VerifiedOwner)->bool {
    matches!(owner,VerifiedOwner::Client(_)) ||
        matches!(owner,VerifiedOwner::Synthetic(_)) && std::env::var_os("USERIO_TEST_FORUM_TOPICS").is_some()
}

fn group_create_ready(config:&Config)->bool {
    let Ok(db)=rusqlite::Connection::open_with_flags(&config.db,rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE) else { return false };
    db.query_row("SELECT EXISTS(SELECT 1 FROM provider_accounts WHERE user_id=?1 AND id=?2 AND provider='telegram' AND enabled=1 AND can_reply=1)",rusqlite::params![config.user,config.account],|r|r.get(0)).unwrap_or(false)
}
fn reply_ready(config:&Config)->bool {
    use std::os::unix::fs::{MetadataExt,PermissionsExt};
    let Some(dir)=std::env::var_os("USERIO_CONNECTOR_REACT_JOURNAL_DIR") else { return false };
    let Ok(meta)=std::fs::symlink_metadata(&dir) else { return false };
    if !meta.file_type().is_dir() || meta.permissions().mode()&0o777!=0o700 || meta.uid()!=unsafe { libc_geteuid() } { return false }
    let path=std::path::Path::new(&dir).join("reaction-claims.sqlite");
    if let Ok(meta)=std::fs::symlink_metadata(path) {
        if !meta.file_type().is_file() || meta.nlink()!=1 || meta.permissions().mode()&0o777!=0o600 || meta.uid()!=unsafe { libc_geteuid() } { return false }
    }
    let Ok(db)=rusqlite::Connection::open_with_flags(&config.db,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else { return false };
    db.query_row("SELECT EXISTS(SELECT 1 FROM provider_accounts WHERE user_id=?1 AND id=?2 AND provider='telegram' AND enabled=1 AND can_reply=1)",rusqlite::params![config.user,config.account],|r|r.get(0)).unwrap_or(false)
}
fn typing_ready(config:&Config)->bool {
    // Existing semantic operation, default off for the running fleet until
    // hosted native conformance and operator-controlled account cutover.
    std::env::var("USERIO_CONNECTOR_ENABLE_TYPING").as_deref()==Ok("1")
        && reply_ready(config) && contact_resolution_ready(config)
}
fn contact_resolution_ready(config:&Config)->bool {
    let Ok(db)=rusqlite::Connection::open_with_flags(&config.db,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else { return false };
    db.query_row("SELECT EXISTS(SELECT 1 FROM provider_accounts WHERE user_id=?1 AND id=?2 AND provider='telegram' AND enabled=1 AND can_read=1)",rusqlite::params![config.user,config.account],|r|r.get(0)).unwrap_or(false)
}
unsafe extern "C" { #[link_name="geteuid"] fn libc_geteuid()->u32; }
pub(crate) fn handle_request(mut request:tiny_http::Request,config:&Config,owner:Option<(&VerifiedOwner,&tokio::runtime::Runtime)>) {
        if request.method() == &tiny_http::Method::Get && matches!(request.url(), "/" | "/telegram-qr/") {
            return crate::account_page::show(request, config, matches!(owner, Some((VerifiedOwner::Client(_), _))));
        }
        if matches!(request.url(), "/state" | "/new" | "/remove" | "/confirm" | "/bot/reconnect"
            | "/telegram-qr/status" | "/telegram-qr/new" | "/telegram-qr/cancel" | "/telegram-qr/remove" | "/telegram-qr/confirm") {
            return crate::enrollment_http::route(request, config);
        }
        let token = std::fs::read_to_string(&config.token_file).ok();
        let authorized = token.as_deref().map(str::trim).filter(|s| !s.is_empty() && !s.chars().any(char::is_whitespace))
            .is_some_and(|token| request.headers().iter().any(|h| h.field.equiv("Authorization") && h.value.as_str() == format!("Bearer {token}")));
        let (status, body) = if !authorized { (401, json!({"error":"unauthorized"})) }
        else if request.method().as_str() == "GET" && request.url() == "/v1/capabilities" {
            let mut caps=vec!["channels.read"];
            if owner.is_some() {caps.extend(["download","history.refresh"]); if contact_resolution_ready(config) {caps.push("contact.resolve")} }
            match owner {
                Some((VerifiedOwner::Client(_),_)) if reply_ready(config)=>caps.extend(["reply","schedule","media_send","scheduled_list","scheduled_edit","scheduled_cancel","button_click"]),
                Some((VerifiedOwner::Synthetic(_),_)) if std::env::var("USERIO_TEST_DRAFT").as_deref()==Ok("1")=>caps.extend(["react","reply","button_click"]),
                Some((VerifiedOwner::Synthetic(_),_)) if std::env::var("USERIO_CONNECTOR_ENABLE_REACT").as_deref()==Ok("1") && std::env::var_os("USERIO_CONNECTOR_REACT_JOURNAL_DIR").is_some()=>caps.push("react"),
                _=>()
            }
            if owner.is_some_and(|(owner,_)| matches!(owner,VerifiedOwner::Client(_))) && contact_resolution_ready(config) {caps.push("read.ack");}
            if owner.is_some_and(|(owner,_)| matches!(owner,VerifiedOwner::Client(_))) && typing_ready(config) {caps.push("typing");}
            if owner.is_some_and(|(owner,_)| group_create_owner(owner)) && group_create_ready(config) { caps.push("group_create"); }
            if owner.is_some_and(|(owner,_)| forum_owner(owner)) && contact_resolution_ready(config) {
                caps.push("forum_topics.list");
                if group_create_ready(config) { caps.push("forum_topics.create"); }
            }
            (200,json!({"version":1,"capabilities":caps}))
        } else if request.method().as_str() == "POST" && matches!(request.url(), "/v1/execute" | "/button/prepare") {
            let prepare = request.url() == "/button/prepare";
            let mut bytes = Vec::new();
            let read = request.as_reader().take(65537).read_to_end(&mut bytes);
            let body = if read.is_ok() && bytes.len() <= 65536 { serde_json::from_slice(&bytes).unwrap_or(Value::Null) } else { Value::Null };
            (200, if prepare {button_prepare::prepare(config,&body,owner)} else {execute(config, &body,owner)})
        } else { (404, json!({"error":"not_found"})) };
        let response = Response::from_string(body.to_string()).with_status_code(StatusCode(status))
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap());
        let _ = request.respond(response);
}


#[cfg(test)]
mod claim_tests {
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
}
