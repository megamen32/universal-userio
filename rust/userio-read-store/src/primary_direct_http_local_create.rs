//! Actual local dashboard create/reuse, with genuine direct write/read
//! admission and exact legacy stored detail response. No VK/Yandex provider
//! create, recipient resolution, send, account grant or fake contact.
use super::*;
use crate::{read_local_create_credential,same_writer_local_create_credential,NativeReadReply,
    create_conversation_key_candidate::effect::{stage_local_create,CreateEffectError},
    ordinary_stored_history::enrichment::completion::direct_local_created_projection_in_snapshot};
use serde_json::{json,Value};

fn trim(s:&str)->&str{s.trim_matches(|c:char|c.is_whitespace()||matches!(c,'\u{001c}'..='\u{001f}'))}
fn field(body:&Value,key:&str)->Result<String,NativeReadReply>{
    match body.get(key){
        None|Some(Value::Null)|Some(Value::Bool(false))=>Ok(String::new()),
        Some(Value::Bool(true))=>Ok("True".into()),
        Some(Value::Number(n)) if n.as_f64()==Some(0.)=>Ok(String::new()),
        Some(Value::Number(n))=>Ok(n.to_string()),
        Some(Value::String(s))=>Ok(trim(s).to_owned()),
        _=>Err(NativeReadReply{status:400,body:json!({"error":"invalid conversation request"})}),
    }
}
pub(crate) fn serve_direct_http_local_create(store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup,
    path:&str,headers:&[(&str,&str)],read_body:impl FnOnce()->Result<Vec<u8>,NativeReadReply>)->NativeReadReply{
    let refusal=|status,error:&str|NativeReadReply{status,body:json!({"error":error})};
    let unavailable=||refusal(503,"conversation writer unavailable");
    let run=||->Result<NativeReadReply,NativeReadReply>{
        if path!="/v1/conversations"{return Err(refusal(404,"not found"));}
        let witness=policy.empty_inbound_registration_witness().ok_or_else(unavailable)?;
        if !witness.proves_no_inbound_match_for(policy){return Err(unavailable());}
        let origin=format!("http://{}",headers.iter().find(|(k,_)|k.eq_ignore_ascii_case("host")).map(|(_,v)|*v).unwrap_or(""));
        if headers.iter().any(|(k,v)|(k.eq_ignore_ascii_case("origin")&&!v.is_empty()&&*v!=origin)||
            k.eq_ignore_ascii_case("Forwarded")||k.eq_ignore_ascii_case("X-Forwarded-Proto")){return Err(refusal(403,"forbidden"));}
        if !store.connection.is_readonly("main").map_err(|_|unavailable())?||!writer.is_autocommit(){return Err(unavailable());}
        let clock=||std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_secs_f64()).map_err(|_|unavailable());
        let started=clock()?;
        let expected=read_local_create_credential(store,policy,headers,path,started)?;
        if read_local_create_credential(store,policy,headers,path,started)?!=expected{return Err(unavailable());}
        let owner=AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
        // Unlike a bare metadata setting, the actual legacy create response
        // is the complete conversation including any prior messages.
        let read=|db:&Connection|operation_capability_enabled(db,owner.user_id(),PrimaryWriteOperation::ConversationGet)
            .map_err(|_|unavailable()).and_then(|enabled|if enabled{Ok(())}else{Err(refusal(403,"read_capability_disabled"))});
        read(&store.connection)?;
        let bytes=read_body()?;
        let body:Value=serde_json::from_slice(&bytes).map_err(|_|refusal(400,"invalid JSON"))?;
        if !body.is_object(){return Err(refusal(400,"JSON object required"));}
        let source=field(&body,"source")?.to_lowercase();
        let sender=field(&body,"sender")?;
        let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|unavailable())?;
        let now=clock()?;
        same_writer_local_create_credential(&tx,policy,headers,path,now,&expected)?;
        read(&tx)?;
        let staged=stage_local_create(&tx,&store.connection,&owner,&source,&sender,now).map_err(|e|match e{
            CreateEffectError::Invalid(reason)=>refusal(400,reason),
            CreateEffectError::Unsupported=>refusal(503,"provider conversation creation unavailable"),
            CreateEffectError::Mismatch=>refusal(409,"conversation key conflict"),
            _=>unavailable(),
        })?;
        // Legacy create calls conversation(), which expires only this owner's
        // proposed drafts. Actual direct writer/read admission precedes it.
        stage_owner_expiry(&tx,&AdmittedDraftExpiry{owner:&owner},&owner,now).map_err(|_|unavailable())?;
        let prepared=direct_local_created_projection_in_snapshot(&tx,&owner,staged.id())
            .map_err(|_|unavailable())?.ok_or_else(unavailable)?;
        same_writer_local_create_credential(&tx,policy,headers,path,clock()?,&expected)?;
        read(&tx)?;
        tx.commit().map_err(|_|unavailable())?;
        if read_local_create_credential(store,policy,headers,path,clock()?)?!=expected{return Err(unavailable());}
        read(&store.connection)?;
        let id=staged.verify_committed(writer,&store.connection,&owner).map_err(|_|unavailable())?;
        let snapshot=store.connection.unchecked_transaction().map_err(|_|unavailable())?;
        let committed=direct_local_created_projection_in_snapshot(&snapshot,&owner,&id)
            .map_err(|_|unavailable())?.ok_or_else(unavailable)?;
        if committed!=prepared{return Err(unavailable());}
        snapshot.commit().map_err(|_|unavailable())?;
        if read_local_create_credential(store,policy,headers,path,clock()?)?!=expected{return Err(unavailable());}
        read(&store.connection)?;
        Ok(NativeReadReply{status:201,body:json!({"conversation":committed})})
    };
    run().unwrap_or_else(|r|r)
}
