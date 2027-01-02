//! Actual local dashboard create/reuse transaction, never provider contact
//! resolution or a grant for the requested account/channel. Existing key,
//! insert, deterministic owner hash and conservative identity readback.
use super::{deterministic_local_id,prepare_create_key,CreateConversationLexemes,CreateKeyObservation,
    CreateKeyCandidate,ObservedExistingConversation,insert_source::INSERT_CONVERSATION,
    readback::{CandidateIdObservation,ConversationRowObservation,ObservedReadback,ReadbackCandidate}};
use crate::{AdmittedOwner,owner_messages_after_metadata::resolve_owner_alias_snapshot};
use rusqlite::{params,Connection,OptionalExtension,Transaction};

#[derive(Debug)]
pub(crate) enum CreateEffectError{Invalid(&'static str),Unsupported,Mismatch,Storage(rusqlite::Error)}
impl From<rusqlite::Error> for CreateEffectError{fn from(e:rusqlite::Error)->Self{Self::Storage(e)}}
fn allowed_source(source:&str)->Result<(),CreateEffectError>{
    match source{
        "vk"|"yandex"=>Err(CreateEffectError::Unsupported),
        "telegram"|"matrix"|"whatsapp"|"phone"|"sms"|"max"|"email"|"gmail"|"dion"=>Ok(()),
        _ if source.starts_with("gmail:")=>Ok(()),
        _=>Err(CreateEffectError::Invalid("unsupported conversation source")),
    }
}
#[derive(Debug,PartialEq)]
struct Row{
    owner:String,id:String,key:String,source:String,sender:String,account:Option<String>,peer:Option<String>,
    kind:Option<String>,route:String,identity:Option<String>,mode:String,updated:f64,
}
impl Row{
    fn observe(&self)->ObservedReadback<'_>{
        ObservedReadback::Found(ConversationRowObservation{
            owner:&self.owner,id:&self.id,key:&self.key,source:&self.source,
            account_ref:self.account.as_deref().unwrap_or(""),peer_id:self.peer.as_deref().unwrap_or(""),
            conversation_kind:self.kind.as_deref().unwrap_or("unknown"),route_label:&self.route,
        })
    }
}
fn row(db:&Connection,user:&str,id:&str)->Result<Option<Row>,CreateEffectError>{
    Ok(db.query_row("SELECT user_id,id,conversation_key,source,sender,account_ref,peer_id,conversation_kind,route_id,identity_id,response_mode,updated_at
        FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",params![user,id],
        |r|Ok(Row{owner:r.get(0)?,id:r.get(1)?,key:r.get(2)?,source:r.get(3)?,sender:r.get(4)?,account:r.get(5)?,peer:r.get(6)?,
            kind:r.get(7)?,route:r.get(8)?,identity:r.get(9)?,mode:r.get(10)?,updated:r.get(11)?})).optional()?)
}
fn key_id(db:&Connection,user:&str,key:&str)->Result<Option<String>,CreateEffectError>{
    let mut statement=db.prepare("SELECT id FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND conversation_key=?2 COLLATE BINARY LIMIT 2")?;
    let ids=statement.query_map(params![user,key],|r|r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    match ids.as_slice(){[]=>Ok(None),[id]=>Ok(Some(id.clone())),_=>Err(CreateEffectError::Mismatch)}
}
pub(crate) struct StagedLocalCreate{owner:String,key:String,id:String,expected:Row,writer:usize,reader:usize}
impl StagedLocalCreate{
    pub(crate) fn id(&self)->&str{&self.id}
    fn verify(&self,db:&Connection,owner:&AdmittedOwner<'_>)->Result<(),CreateEffectError>{
        if self.owner!=owner.user_id()||key_id(db,&self.owner,&self.key)?.as_deref()!=Some(&self.id)||
            row(db,&self.owner,&self.id)?.as_ref()!=Some(&self.expected)||
            resolve_owner_alias_snapshot(db,owner,&self.id).map_err(|_|CreateEffectError::Mismatch)?!=self.id{
            return Err(CreateEffectError::Mismatch);
        }
        Ok(())
    }
    pub(crate) fn verify_committed(self,writer:&Connection,reader:&Connection,owner:&AdmittedOwner<'_>)->Result<String,CreateEffectError>{
        if !writer.is_autocommit()||!reader.is_autocommit()||self.writer!=writer as *const Connection as usize||
            self.reader!=reader as *const Connection as usize{return Err(CreateEffectError::Mismatch);}
        let w=writer.unchecked_transaction()?;self.verify(&w,owner)?;w.commit()?;
        let r=reader.unchecked_transaction()?;self.verify(&r,owner)?;r.commit()?;
        Ok(self.id)
    }
}
pub(crate) fn stage_local_create(tx:&Transaction<'_>,reader:&Connection,owner:&AdmittedOwner<'_>,source:&str,sender:&str,now:f64)
    ->Result<StagedLocalCreate,CreateEffectError>{
    if tx.is_autocommit()||!now.is_finite(){return Err(CreateEffectError::Mismatch);}
    allowed_source(source)?;
    if sender.is_empty(){return Err(CreateEffectError::Invalid("sender is required"));}
    let folded=userio_core::search_raw_normalize::default_full_casefold(sender.chars(),sender.len());
    // The existing ordinary HTTP route deliberately passes no account/peer
    // grant. The submitted account_ref is not used by this local branch.
    let prepared=prepare_create_key(owner,CreateConversationLexemes{source,sender,sender_folded:&folded,account_ref:"",peer_id:""})
        .map_err(|_|CreateEffectError::Mismatch)?;
    let user=owner.user_id();let key=prepared.key();
    let mut existing=key_id(tx,user,key)?;
    if existing.is_none()&&source=="phone"{
        // Historical phone keys may have been replaced by grouped call
        // identities. Observe the actual fallback instead of creating a
        // duplicate. A nonmatching canonical key is refused below.
        existing=tx.query_row("SELECT m.conversation_id FROM main.messages m JOIN main.conversations c
            ON c.user_id=m.user_id AND c.id=m.conversation_id
            WHERE m.user_id=?1 COLLATE BINARY AND m.source='phone' AND m.sender=?2 LIMIT 1",params![user,sender],|r|r.get(0)).optional()?;
    }
    let existing=existing.map(|id|resolve_owner_alias_snapshot(tx,owner,&id).map_err(|_|CreateEffectError::Mismatch)).transpose()?;
    let observed=existing.as_deref().map(ObservedExistingConversation::Found).unwrap_or(ObservedExistingConversation::Absent);
    let id=match prepared.select_candidate(Some(CreateKeyObservation{owner:user,source,account_ref:"",peer_id:"",key,existing:observed}))
        .map_err(|_|CreateEffectError::Mismatch)?{
        CreateKeyCandidate::Existing(id)=>id.to_owned(),
        CreateKeyCandidate::RequiresNewCandidate=>deterministic_local_id(user,key),
    };
    let before=row(tx,user,&id)?;
    // Refuse the exact key/id collision before writing; historical alias
    // fallback is not permission to insert or return a different key.
    if before.as_ref().is_some_and(|r|r.key!=key)||existing.is_some()!=before.is_some(){return Err(CreateEffectError::Mismatch);}
    let metadata=prepared.insert_metadata(None,now).map_err(|_|CreateEffectError::Mismatch)?;
    let changed=tx.execute(INSERT_CONVERSATION,params![metadata.owner,id,metadata.key,metadata.route_label,metadata.source,metadata.sender,metadata.observed_at])?;
    if changed!=(before.is_none() as usize){return Err(CreateEffectError::Mismatch);}
    let after=row(tx,user,&id)?.ok_or(CreateEffectError::Mismatch)?;
    let by_key=key_id(tx,user,key)?.ok_or(CreateEffectError::Mismatch)?;
    let by_key_row=row(tx,user,&by_key)?.ok_or(CreateEffectError::Mismatch)?;
    match prepared.readback_candidate(CandidateIdObservation{owner:user,key,source,account_ref:"",peer_id:"",id:&id},
        Some(by_key_row.observe()),Some(after.observe()),"unknown",None).map_err(|_|CreateEffectError::Mismatch)?{
        ReadbackCandidate::ObservedIdentity{telegram_proposal:None}=>(),
        _=>return Err(CreateEffectError::Mismatch),
    }
    if before.as_ref().is_some_and(|old|old!=&after)||!after.updated.is_finite(){return Err(CreateEffectError::Mismatch);}
    if before.is_none()&&(after.source!=source||after.sender!=sender||after.route!=source||after.identity.is_some()||
        after.mode!="approve"||after.updated!=now||after.account.as_deref().unwrap_or("")!=""||after.peer.as_deref().unwrap_or("")!=""){
        return Err(CreateEffectError::Mismatch);
    }
    let staged=StagedLocalCreate{owner:user.to_owned(),key:key.to_owned(),id,expected:after,
        writer:&**tx as *const Connection as usize,reader:reader as *const Connection as usize};
    staged.verify(tx,owner)?;
    Ok(staged)
}
#[cfg(test)]
#[path="create_conversation_effect_tests.rs"]
mod tests;
