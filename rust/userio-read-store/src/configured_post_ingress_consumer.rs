//! Actual retained connected-worker auto-reply no-send consumer. Matching or
//! unsupported possible sends remain pending until an admitted native sender
//! owns the provider/manual-approval boundary. This never claims a delivery.
use super::{lookup_owner_rows, VerifiedConfiguredOwner};
use crate::{owner_read_router::project_capability_status, ReadStore};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

#[derive(Debug)]
pub(crate) enum ListenerQueueError {
    Storage(rusqlite::Error),
    Scope,
    Readback,
}
impl From<rusqlite::Error> for ListenerQueueError {
    fn from(error: rusqlite::Error) -> Self { Self::Storage(error) }
}
#[derive(Default, Debug)]
pub(crate) struct ListenerQueueOutcome {
    pub(crate) retired: usize,
    pub(crate) pending: usize,
}
#[derive(Debug)]
struct Event {
    message: String, conversation: String, created_at: f64,
    body: String, direction: String, received_at: f64, bot: i64,
    outbox: Option<String>, deleted: Option<f64>, route: String,
}

fn table(db:&Connection,name:&str)->Result<bool,ListenerQueueError>{
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name=?1 COLLATE BINARY)",[name],|r|r.get(0))?)
}
fn event_rows(db:&Connection,user:&str,source:&str,account:&str)->Result<Vec<Event>,ListenerQueueError>{
    let mut statement=db.prepare(
        "SELECT q.message_id,q.conversation_id,q.created_at,m.body,m.direction,m.received_at,m.sender_is_bot,m.outbox_receipt,m.deleted_at,c.route_id
         FROM main.post_ingress_listener_queue q
         LEFT JOIN main.messages m ON m.user_id=q.user_id COLLATE BINARY AND m.source=q.source COLLATE BINARY AND m.message_id=q.message_id COLLATE BINARY AND m.conversation_id=q.conversation_id COLLATE BINARY
         LEFT JOIN main.conversations c ON c.user_id=q.user_id COLLATE BINARY AND c.id=q.conversation_id COLLATE BINARY AND c.source=q.source COLLATE BINARY AND c.account_ref=q.account_ref COLLATE BINARY
         WHERE q.user_id=?1 COLLATE BINARY AND q.source=?2 COLLATE BINARY AND q.account_ref=?3 COLLATE BINARY AND q.auto_reply_done_at IS NULL
         ORDER BY q.created_at,q.message_id LIMIT 128")?;
    let rows=statement.query_map(params![user,source,account],|r|Ok(Event{
        message:r.get(0)?,conversation:r.get(1)?,created_at:r.get(2)?,body:r.get(3)?,
        direction:r.get(4)?,received_at:r.get(5)?,bot:r.get(6)?,outbox:r.get(7)?,deleted:r.get(8)?,route:r.get(9)?
    }))?;
    Ok(rows.collect::<Result<_,_>>()?)
}
fn trim_python(s:&str)->&str{
    s.trim_matches(|ch:char|ch.is_whitespace()||matches!(ch,'\u{001c}'..='\u{001f}'))
}
fn terminal_without_send(db:&Connection,user:&str,source:&str,account:&str,event:&Event,now:f64,reply:bool,send:bool)->Result<bool,ListenerQueueError>{
    if !event.created_at.is_finite()||!event.received_at.is_finite()||!matches!(event.bot,0|1) {
        return Err(ListenerQueueError::Scope);
    }
    let age=now-event.received_at;
    if !reply||!send||event.direction!="incoming"||event.bot==1||event.outbox.as_ref().is_some_and(|s|!s.is_empty())
      ||event.deleted.is_some()||trim_python(&event.body).is_empty()||age>300.||age< -60. {
        return Ok(true);
    }
    let ai_disabled:Option<String>=db.query_row("SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key=?2 COLLATE BINARY",params![user,format!("ai_disabled_account:{account}")],|r|r.get(0)).optional()?;
    if ai_disabled.as_deref()==Some("1") {return Ok(true);}
    let default_owner=lookup_owner_rows(db).map_err(|_|ListenerQueueError::Scope)?;
    if default_owner.user_id()!=user {
        let public=if source.starts_with("email:")||source.starts_with("gmail:"){"mail"}else{source};
        let allowed:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.channel_routes WHERE user_id=?1 COLLATE BINARY AND source IN (?2,?3) AND route_id=?4 COLLATE BINARY)",params![user,source,public,event.route],|r|r.get(0))?;
        if !allowed {return Ok(true);}
    }
    // Existing legacy delivery records already suppress retries, including
    // claimed/unknown. No mutation of them and no inferred provider success.
    if table(db,"auto_reply_deliveries")? {
        let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.auto_reply_deliveries WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND account_ref=?3 COLLATE BINARY AND message_id=?4 COLLATE BINARY)",params![user,source,account,event.message],|r|r.get(0))?;
        if exists {return Ok(true);}
    }
    // A missing rule schema is not proof of no configured rules.
    if !table(db,"auto_reply_rules")? {return Ok(false);}
    let sample:String=event.body.chars().take(4096).collect();
    let mut statement=db.prepare("SELECT match_type,pattern,flags FROM main.auto_reply_rules WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY AND enabled=1 ORDER BY position,id")?;
    let mut rows=statement.query(params![user,event.conversation])?;
    while let Some(row)=rows.next()? {
        let kind:String=row.get(0)?;let pattern:String=row.get(1)?;let flags:String=row.get(2)?;
        // Regex remains unavailable: never discard a rule which could
        // match under the legacy backend. The existing pinned Unicode15
        // full casefold now supplies exact literal keyword semantics.
        if kind!="keyword"||pattern.is_empty() {return Ok(false);}
        if userio_core::auto_reply_keyword::keyword_matches(&pattern,&sample,flags.contains('i')) {return Ok(false);}
    }
    Ok(true)
}

pub(crate) fn consume_selected_listener_queue(store:&ReadStore,owner:&VerifiedConfiguredOwner<'_>,writer:&mut Connection,now:f64)->Result<ListenerQueueOutcome,ListenerQueueError>{
    if !now.is_finite()||!writer.is_autocommit(){return Err(ListenerQueueError::Scope);}
    let (account,provider)=owner.selected_poll_account().ok_or(ListenerQueueError::Scope)?;
    // Selected account proof is derived from the actual global worker slot,
    // not caller-supplied owner or source. No send capability is minted.
    let source=match provider {"max"=>"max","vk"=>"vk","email"|"matrix"=>account,_=>return Err(ListenerQueueError::Scope)};
    let selected=owner.current_identity(store).map_err(|_|ListenerQueueError::Scope)?;
    if owner.observe_current_writer_identity(writer).map_err(|_|ListenerQueueError::Scope)?!=*selected{return Err(ListenerQueueError::Scope);}
    if !table(writer,"post_ingress_listener_queue")? {return Ok(ListenerQueueOutcome::default());}
    let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if owner.observe_current_writer_identity(&tx).map_err(|_|ListenerQueueError::Scope)?!=*selected{return Err(ListenerQueueError::Scope);}
    let user=selected.user_id();
    let reply:i64=tx.query_row("SELECT can_reply FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY AND provider=?3 COLLATE BINARY AND enabled=1",params![user,account,provider],|r|r.get(0))?;
    if !matches!(reply,0|1){return Err(ListenerQueueError::Scope);}
    let value:Option<String>=tx.query_row(include_str!("owner_send_preference_value.sql"),[user],|r|r.get(0)).optional()?;
    let send=project_capability_status(value.as_deref());
    let mut retired=Vec::new();let mut pending=0;
    for event in event_rows(&tx,user,source,account)? {
        if terminal_without_send(&tx,user,source,account,&event,now,reply==1,send)?{
            stage_terminal(&tx,user,source,account,&event,now)?;
            retired.push(event);
        } else {pending+=1;}
    }
    if owner.observe_current_writer_identity(&tx).map_err(|_|ListenerQueueError::Scope)?!=*selected{return Err(ListenerQueueError::Scope);}
    for event in &retired {verify_terminal(&tx,user,source,account,event,now)?;}
    tx.commit()?;
    if owner.observe_current_writer_identity(writer).map_err(|_|ListenerQueueError::Scope)?!=*selected||
        owner.current_identity(store).map_err(|_|ListenerQueueError::Scope)?!=selected{return Err(ListenerQueueError::Scope);}
    for event in &retired {
        verify_terminal(writer,user,source,account,event,now)?;
        verify_terminal(&store.connection,user,source,account,event,now)?;
    }
    Ok(ListenerQueueOutcome{retired:retired.len(),pending})
}

fn stage_terminal(db:&Connection,user:&str,source:&str,account:&str,event:&Event,now:f64)->Result<(),ListenerQueueError>{
    if db.execute(include_str!("inbound_listener_queue_terminal.sql"),params![now,user,source,account,event.message,event.conversation,event.created_at])?!=1{
        return Err(ListenerQueueError::Readback);
    }
    verify_terminal(db,user,source,account,event,now)
}
fn verify_terminal(db:&Connection,user:&str,source:&str,account:&str,event:&Event,now:f64)->Result<(),ListenerQueueError>{
    let actual:Option<f64>=db.query_row("SELECT auto_reply_done_at FROM main.post_ingress_listener_queue WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND account_ref=?3 COLLATE BINARY AND message_id=?4 COLLATE BINARY AND conversation_id=?5 COLLATE BINARY AND created_at=?6",params![user,source,account,event.message,event.conversation,event.created_at],|r|r.get(0))?;
    if actual!=Some(now){return Err(ListenerQueueError::Readback);}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_terminal_no_send_or_no_match_and_pending_rule_preserve_queue() {
        let db=Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("inbound_listener_queue_schema.sql")).unwrap();
        db.execute_batch("CREATE TABLE settings(key TEXT,value TEXT);CREATE TABLE users(id TEXT,username TEXT,role TEXT);INSERT INTO settings VALUES('service_owner_user_id','owner');INSERT INTO users VALUES('owner','owner','owner');CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT);CREATE TABLE auto_reply_rules(user_id TEXT,id TEXT,conversation_id TEXT,match_type TEXT,pattern TEXT,flags TEXT,enabled INTEGER,position INTEGER);CREATE TABLE auto_reply_deliveries(user_id TEXT,source TEXT,account_ref TEXT,message_id TEXT);INSERT INTO post_ingress_listener_queue(user_id,source,account_ref,message_id,conversation_id,created_at) VALUES('owner','max','max:10','id','conv',100.)").unwrap();
        let event=Event {message:"id".into(),conversation:"conv".into(),created_at:100.,body:"hello".into(),direction:"incoming".into(),received_at:100.,bot:0,outbox:None,deleted:None,route:"route".into()};
        let terminal=|reply,send,now| terminal_without_send(&db,"owner","max","max:10",&event,now,reply,send).unwrap();
        assert!(terminal(false,true,100.));assert!(terminal(true,false,100.));assert!(terminal(true,true,401.));assert!(terminal(true,true,39.));
        assert!(terminal(true,true,100.));
        db.execute("INSERT INTO auto_reply_rules VALUES('foreign','r','conv','keyword','hello','',1,1)",[]).unwrap();
        assert!(terminal(true,true,100.));
        db.execute("INSERT INTO auto_reply_rules VALUES('owner','r','conv','keyword','HELLO','i',1,1)",[]).unwrap();
        assert!(!terminal(true,true,100.));
        db.execute("UPDATE auto_reply_rules SET pattern='привет' WHERE user_id='owner'",[]).unwrap();
        let unicode=Event{message:event.message.clone(),conversation:event.conversation.clone(),created_at:event.created_at,body:"ПРИВЕТ".into(),direction:event.direction.clone(),received_at:event.received_at,bot:0,outbox:None,deleted:None,route:event.route.clone()};
        assert!(!terminal_without_send(&db,"owner","max","max:10",&unicode,100.,true,true).unwrap());
        db.execute("UPDATE auto_reply_rules SET match_type='regex' WHERE user_id='owner'",[]).unwrap();
        assert!(!terminal(true,true,100.));
        db.execute("INSERT INTO auto_reply_deliveries VALUES('owner','max','max:10','id')",[]).unwrap();
        assert!(terminal(true,true,100.));
        stage_terminal(&db,"owner","max","max:10",&event,100.).unwrap();
        verify_terminal(&db,"owner","max","max:10",&event,100.).unwrap();
        assert!(stage_terminal(&db,"owner","max","max:10",&event,101.).is_err());
        assert_eq!(db.query_row("SELECT COUNT(*) FROM auto_reply_deliveries",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }
}
