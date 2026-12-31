//! Existing local reply-account assignment, not a provider/account grant.
//! The selected actual direct principal and writer supply the owner scope.
use super::{raw_http_head::PendingPrimaryMcp,workspace_claim::{clock,read_credential,same_writer_credential},NativeReadReply};
use crate::{auth_startup_config::SelectedAuthStartup,conversation_identity::account_pin::stage_account_pin,AdmittedOwner,ReadStore};
use rusqlite::{Connection,TransactionBehavior};
use serde_json::{json,Value};

fn reply(status:u16,error:&str)->NativeReadReply{NativeReadReply{status,body:json!({"error":error})}}
fn unavailable()->NativeReadReply{reply(503,"account assignment writer unavailable")}
fn trim(s:&str)->&str{s.trim_matches(|c:char|c.is_whitespace()||matches!(c,'\u{001c}'..='\u{001f}'))}
fn field(body:&Value,key:&str)->Result<String,NativeReadReply>{
    match body.get(key){
        None|Some(Value::Null)|Some(Value::Bool(false))=>Ok(String::new()),
        Some(Value::Bool(true))=>Ok("True".into()),
        Some(Value::Number(n)) if n.as_f64()==Some(0.)=>Ok(String::new()),
        Some(Value::Number(n))=>Ok(n.to_string()),
        Some(Value::String(s))=>Ok(trim(s).to_owned()),
        _=>Err(reply(400,"invalid account assignment")),
    }
}
fn serve(pending:PendingPrimaryMcp<'_>,store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup)->Result<NativeReadReply,NativeReadReply>{
    let path=pending.head().raw_target().to_owned();
    if pending.head().method()!="POST"||path!="/v1/conversations/set-account"{return Err(reply(404,"not found"));}
    let owned:Vec<_>=pending.head().header_pairs().map(|(k,v)|(k.to_owned(),v.to_owned())).collect();
    let headers:Vec<_>=owned.iter().map(|(k,v)|(k.as_str(),v.as_str())).collect();
    let inbound=policy.empty_inbound_registration_witness().ok_or_else(unavailable)?;
    if !inbound.proves_no_inbound_match_for(policy){return Err(unavailable());}
    let origin=format!("http://{}",headers.iter().find(|(k,_)|k.eq_ignore_ascii_case("host")).map(|(_,v)|*v).unwrap_or(""));
    if headers.iter().any(|(k,v)|k.eq_ignore_ascii_case("origin")&&!v.is_empty()&&*v!=origin){return Err(reply(403,"forbidden"));}
    if !store.connection.is_readonly("main").map_err(|_|unavailable())?||!writer.is_autocommit(){return Err(unavailable());}
    let started=clock()?;
    let expected=read_credential(store,policy,&headers,&path,started)?;
    if read_credential(store,policy,&headers,&path,started)?!=expected{return Err(unavailable());}
    let raw=pending.read_body().map_err(super::receive_refusal)?;
    let value:Value=serde_json::from_slice(raw.body()).map_err(|_|reply(400,"invalid JSON"))?;
    if !value.is_object(){return Err(reply(400,"invalid JSON"));}
    let id=field(&value,"conversation_id")?;
    if id.is_empty(){return Err(reply(400,"conversation_id is required"));}
    let account=field(&value,"account_id")?;
    let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|unavailable())?;
    let now=clock()?;
    same_writer_credential(&tx,policy,&headers,&path,now,&expected)?;
    let owner=AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
    // Legacy has no additional send/read capability gate or account grant;
    // pending approvals/phone identity protect the current local pin.
    let staged=stage_account_pin(&tx,&store.connection,&owner,&id,&account).map_err(|_|unavailable())?;
    let finished=clock()?;
    if finished<now{return Err(unavailable());}
    same_writer_credential(&tx,policy,&headers,&path,finished,&expected)?;
    tx.commit().map_err(|_|unavailable())?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    let updated=staged.verify_committed(writer,&store.connection,&owner).map_err(|_|unavailable())?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    Ok(NativeReadReply{status:if updated{200}else{404},body:json!({"updated":updated})})
}
pub(super) fn serve_account_pin(pending:PendingPrimaryMcp<'_>,store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup)->NativeReadReply{
    serve(pending,store,writer,policy).unwrap_or_else(|r|r)
}
