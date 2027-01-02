//! Full existing automatic claim event response from the admitted transaction.
//! Reuse the native metadata wire and token allocator with actual body lexemes,
//! owner-only cache maintenance and exact legacy anchor/policy projection.
use crate::{
    bounded_context_descriptor_producer::read_descriptor_snapshot,
    bounded_context_final_budget::{project_context_budget,ContextCandidateObservation},
    bounded_context_metadata_window::BoundedContextSelection,
    owner_context_preference::{read_owner_context_policy,read_owner_context_window_limits},
    owner_messages_after_metadata::{resolve_owner_alias_snapshot,resolve_store_anchor_snapshot},
    ordinary_base_order_observation::postbase::summary_maintenance_effect::stage_selected_summary_maintenance,
    workspace_chat_policy::ReadCapabilityFact,AdmittedOwner,ReadStore,
};
use rusqlite::{params,Connection,OptionalExtension,Transaction};
use serde_json::{json,Value};

#[derive(Debug)]
pub(crate) enum ClaimContextError { Scope,Storage(rusqlite::Error),Observation }
impl From<rusqlite::Error> for ClaimContextError {
    fn from(error:rusqlite::Error)->Self{Self::Storage(error)}
}

fn recent_context(db:&Connection,owner:&AdmittedOwner<'_>,conversation:&str,message:&str)->Result<Value,ClaimContextError>{
    let limits=read_owner_context_window_limits(db,owner).map_err(|_|ClaimContextError::Observation)?;
    let count=usize::try_from(limits.message_count).map_err(|_|ClaimContextError::Observation)?;
    let tokens=usize::try_from(limits.token_budget).map_err(|_|ClaimContextError::Observation)?;
    let selected=read_descriptor_snapshot(db,owner,BoundedContextSelection{
        conversation_id:conversation,current_message_id:message,current_message_source:"",
        current_message_rowid:None,before_message_id:"",message_limit:None,token_limit:None,
    },Some(limits)).map_err(|_|ClaimContextError::Observation)?;
    let chat=selected.conversation_id;
    let mut window=Vec::new();let mut data=Vec::new();
    for row in selected.rows {
        let body:String=db.query_row(include_str!("workspace_claim_context_body.sql"),
            params![owner.user_id(),chat,row.selected.rowid,row.selected.source,row.selected.message_id],
            |r|r.get(0))?;
        data.push((row.sender_lexeme,row.attachment_list_nonempty,row.metadata_wire,body));
        window.push(row.selected);
    }
    let observations:Vec<_>=window.iter().zip(&data).map(|(row,(sender,attachments,wire,body))|ContextCandidateObservation{
        owner:owner.user_id(),conversation_id:&chat,rowid:row.rowid,source:&row.source,
        message_id:&row.message_id,direction:&row.direction,received_at:row.received_at,
        sender_lexeme:Some(sender),body_lexeme:Some(body),attachment_list_nonempty:Some(*attachments),metadata_wire:Some(wire),
    }).collect();
    let budget=project_context_budget(owner,&chat,&window,&observations,count,tokens)
        .map_err(|_|ClaimContextError::Observation)?;
    let rows=budget.into_iter().map(|row|{
        let mut item:Value=serde_json::from_str(row.metadata_wire).map_err(|_|ClaimContextError::Observation)?;
        item["body"]=json!(row.body_prefix);item["body_truncated"]=json!(row.body_truncated);
        Ok(item)
    }).collect::<Result<Vec<_>,ClaimContextError>>()?;
    Ok(json!(rows))
}

fn cached_summary(db:&Connection,owner:&AdmittedOwner<'_>,conversation:&str,message:&str)->Result<String,ClaimContextError>{
    let chat=resolve_owner_alias_snapshot(db,owner,conversation).map_err(|_|ClaimContextError::Observation)?;
    let row:Option<(String,i64)>=db.query_row("SELECT summary,through_message_rowid FROM main.conversation_summaries WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY",
        params![owner.user_id(),chat],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let Some((summary,through))=row else{return Ok(String::new())};
    let Some(anchor)=resolve_store_anchor_snapshot(db,owner,&chat,message,"",None).map_err(|_|ClaimContextError::Observation)?
        else{return Ok(String::new())};
    let beyond:bool=db.query_row(include_str!("workspace_claim_context_summary_fence.sql"),
        params![owner.user_id(),chat,through,anchor],|r|r.get(0))?;
    Ok(if beyond{String::new()}else{summary})
}
fn event(db:&Connection,owner:&AdmittedOwner<'_>,seq:i64,batch:bool)->Result<Value,ClaimContextError>{
    let mut result=db.query_row(
        "SELECT e.seq,e.source,e.message_id,e.conversation_id,e.eligible,e.reconciled,
                m.sender,m.body,m.received_at,m.direction,m.sender_is_bot,
                c.route_id,c.account_ref,c.peer_id,c.conversation_kind
         FROM main.workspace_events e
         JOIN main.messages m ON m.user_id=e.user_id AND m.source=e.source AND m.message_id=e.message_id
         JOIN main.conversations c ON c.user_id=e.user_id AND c.id=e.conversation_id
         WHERE e.user_id=?1 COLLATE BINARY AND e.seq=?2",params![owner.user_id(),seq],|r|{
            let received:f64=r.get(8)?;
            Ok((json!({"seq":r.get::<_,i64>(0)?,"source":r.get::<_,String>(1)?,"message_id":r.get::<_,String>(2)?,
                "conversation_id":r.get::<_,String>(3)?,"sender":r.get::<_,String>(6)?,"body":r.get::<_,String>(7)?,
                "received_at":received,"direction":r.get::<_,String>(9)?,"sender_is_bot":r.get::<_,i64>(10)?,
                "route_id":r.get::<_,String>(11)?,"account_ref":r.get::<_,String>(12)?,"peer_id":r.get::<_,String>(13)?,
                "conversation_kind":r.get::<_,String>(14)?}),r.get::<_,i64>(4)?,r.get::<_,i64>(5)?,received))
        })?;
    if !result.3.is_finite()||!matches!(result.1,0|1)||!matches!(result.2,0|1){return Err(ClaimContextError::Observation);}
    if batch{result.0["eligible"]=json!(result.1);result.0["reconciled"]=json!(result.2);}
    Ok(result.0)
}
fn compose(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,read:ReadCapabilityFact,seq:i64)->Result<Value,ClaimContextError>{
    if read!=ReadCapabilityFact::Enabled||tx.is_autocommit()||seq<=0{return Err(ClaimContextError::Scope);}
    let mut leader=event(tx,owner,seq,false)?;
    let conversation=leader["conversation_id"].as_str().ok_or(ClaimContextError::Observation)?;
    let message=leader["message_id"].as_str().ok_or(ClaimContextError::Observation)?;
    let recent=recent_context(tx,owner,conversation,message)?;
    let summary=cached_summary(tx,owner,conversation,message)?;
    let policy=read_owner_context_policy(tx,owner).map_err(|_|ClaimContextError::Observation)?;
    let mut statement=tx.prepare("SELECT event_seq FROM main.workspace_batches WHERE user_id=?1 COLLATE BINARY AND leader_seq=?2 ORDER BY event_seq")?;
    let mut members=statement.query_map(params![owner.user_id(),seq],|r|r.get::<_,i64>(0))?.collect::<Result<Vec<_>,_>>()?;
    if members.is_empty(){members.push(seq);}
    let mut batch=Vec::new();
    for member in members {
        let check=ReadStore::automatic_preflight_in_admitted_transaction(owner,member,read,tx).map_err(|_|ClaimContextError::Observation)?;
        if check["needed"].as_bool().ok_or(ClaimContextError::Observation)?{batch.push(event(tx,owner,member,true)?);}
    }
    leader["batch_messages"]=json!(batch);leader["recent_context"]=recent;leader["cached_summary"]=json!(summary);
    leader["context_policy"]=policy;
    Ok(leader)
}
/// Stage the actual legacy cache purge and complete response inside the same
/// immediate lease transaction; malformed context means caller rolls back.
pub(crate) fn stage_claim_context(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,read:ReadCapabilityFact,seq:i64,now:f64)->Result<Value,ClaimContextError>{
    if read!=ReadCapabilityFact::Enabled||tx.is_autocommit(){return Err(ClaimContextError::Scope);}
    stage_selected_summary_maintenance(tx,owner,now).map_err(|_|ClaimContextError::Observation)?;
    compose(tx,owner,read,seq)
}
/// Exact full event readback after actual lease commit; never runs cache purge
/// on the read-only reader and never synthesizes missing context.
pub(crate) fn verify_claim_context(snapshot:&Transaction<'_>,owner:&AdmittedOwner<'_>,read:ReadCapabilityFact,seq:i64,expected:&Value)->Result<(),ClaimContextError>{
    if &compose(snapshot,owner,read,seq)?!=expected{return Err(ClaimContextError::Observation);}
    Ok(())
}
/// Existing MCP top-level event truncation only; REST returns full event.
pub(crate) fn project_mcp_claim_event(mut event:Value)->Result<Value,ClaimContextError>{
    let body=event["body"].as_str().ok_or(ClaimContextError::Observation)?;
    if body.chars().count()>4096 {
        let prefix:String=body.chars().take(4096).collect();
        event["body"]=json!(prefix);event["body_truncated"]=json!(true);
    }
    Ok(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_claim_full_body_budget_batch_and_owner_cache_without_foreign_mutation() {
        let mut db=Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../tests/fixtures/workspace_chat_policy.sql")).unwrap();
        db.execute_batch("ALTER TABLE conversations ADD COLUMN route_id TEXT NOT NULL DEFAULT 'route';
        CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,sender_is_bot INTEGER,deleted_at REAL,seen_at REAL,provider_read INTEGER,PRIMARY KEY(user_id,source,message_id));
        CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,attachment_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
        CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER,queued_at REAL);
        CREATE TABLE workspace_batches(user_id TEXT,leader_seq INTEGER,event_seq INTEGER,PRIMARY KEY(user_id,event_seq));
        CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,summary TEXT,updated_at REAL,through_message_rowid INTEGER,through_message_id TEXT,summarized_message_count INTEGER,PRIMARY KEY(user_id,conversation_id));
        INSERT INTO conversations(user_id,id,source,account_ref,peer_id,sender,conversation_kind,updated_at) VALUES('owner','c','telegram','tg:10','20','sender','direct',1),('other','c','telegram','tg:10','20','other','direct',1);
        INSERT INTO messages VALUES('owner','telegram','a','c',' one  sender ',' old text ','incoming',1,0,NULL,NULL,NULL),('owner','telegram','b','c','sender','','incoming',2,0,NULL,NULL,NULL),('owner','telegram','target','c','sender','current','incoming',3,0,NULL,NULL,NULL),('owner','telegram','future','c','sender','future','incoming',4,0,NULL,NULL,NULL),('other','telegram','a','c','other','private','incoming',1,0,NULL,NULL,NULL);
        INSERT INTO message_attachments VALUES('owner','telegram','b',0,'document','text/plain','a.txt',2,'id');
        INSERT INTO workspace_events VALUES(1,'owner','telegram','a','c',1,0,1),(3,'owner','telegram','target','c',1,0,2);
        INSERT INTO workspace_batches VALUES('owner',3,1),('owner',3,3);
        INSERT INTO user_preferences VALUES('owner','context_message_count','2',1),('owner','context_token_budget','1000',1);
        INSERT INTO conversation_summaries VALUES('owner','c',' old cache ',100,1,'a',1),('other','c',' untouched ',100,5,'a',1);").unwrap();
        let owner=AdmittedOwner::from_admission("owner").unwrap();
        let tx=db.transaction().unwrap();
        let value=stage_claim_context(&tx,&owner,ReadCapabilityFact::Enabled,3,200.).unwrap();
        assert_eq!(value["body"],"current");assert!(value.get("eligible").is_none());
        assert_eq!(value["recent_context"][0]["body"],"old text");
        assert_eq!(value["recent_context"][0]["sender"],"one sender");
        assert_eq!(value["recent_context"][1]["message_id"],"b");
        assert_eq!(value["recent_context"][1]["attachments"][0]["filename"],"a.txt");
        assert_eq!(value["batch_messages"].as_array().unwrap().len(),2);
        assert_eq!(value["context_policy"]["message_count"],2);
        assert!(value["context_policy"].get("models").is_none());
        assert_eq!(value["cached_summary"],"old cache");
        verify_claim_context(&tx,&owner,ReadCapabilityFact::Enabled,3,&value).unwrap();
        assert_eq!(tx.query_row("SELECT summary FROM conversation_summaries WHERE user_id='other'",[],|r|r.get::<_,String>(0)).unwrap()," untouched ");
        tx.rollback().unwrap();
        assert_eq!(db.query_row("SELECT summary FROM conversation_summaries WHERE user_id='owner'",[],|r|r.get::<_,String>(0)).unwrap()," old cache ");
    }
}
