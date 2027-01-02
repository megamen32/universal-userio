//! Existing direct REST workspace claim and lease lifecycle. Raw local
//! framing supplies one actual body; direct credentials and PostOuter
//! restrictions are reobserved on the retained reader and exact writer.
use super::{raw_http_head::{workspace_claim_route,PendingPrimaryMcp,WorkspaceClaimRoute},NativeReadReply};
use crate::{
    auth_startup_config::SelectedAuthStartup,
    configured_auth_match::ProxyRouteEligibility,
    configured_owner_principal::{observe_configured_write_owner,ConfiguredOwnerFacts},
    http_credential_dispatch::ObservedHttpCredential,
    owner_read_router::{project_capability_status,validate_preference_schema},
    principal_resolution::PrincipalOrigin,
    private_stored_token::{match_stored_bearer,Scope,StoredGateObservation,StoredTokenMetadata,VerifiedStoredToken},
    request_credential_selection::RequestCredentialSelection,
    web_session_projection::{observe_web_session_in_write_transaction,ObservedWebSession},
    workspace_chat_policy::ReadCapabilityFact,
    workspace_chat_policy_reader::{
        automatic_claim::{stage_automatic_claim,AutomaticClaimError,StagedAutomaticClaim},
        claim_transition::{stage_transition,StagedTransition,Transition,TransitionError},
    },
    AdmittedOwner,ReadStore,
};
use rusqlite::{Connection,OptionalExtension,Transaction,TransactionBehavior};
use serde_json::{json,Value};
use std::time::{SystemTime,UNIX_EPOCH};
use userio_core::{RestrictionRefusalObservation,StoredHttpStage};

fn reply(status:u16,error:&str)->NativeReadReply{NativeReadReply{status,body:json!({"error":error})}}
fn unavailable()->NativeReadReply{reply(503,"workspace claim writer unavailable")}
pub(super) fn clock()->Result<f64,NativeReadReply>{SystemTime::now().duration_since(UNIX_EPOCH).map(|d|d.as_secs_f64()).map_err(|_|unavailable())}
#[derive(Clone,Eq,PartialEq)]
pub(crate) struct Identity{user:String,username:String,role:String}
impl Identity{
    fn configured(facts:&ConfiguredOwnerFacts)->Self{Self{user:facts.user_id().into(),username:facts.username().into(),role:facts.role().into()}}
    fn web(observed:&ObservedWebSession)->Option<Self>{
        if let ObservedWebSession::Projected{user_id,username,role,service_account:false,read_only:false}=observed{
            Some(Self{user:user_id.clone(),username:username.clone(),role:role.clone()})
        }else{None}
    }
}
#[derive(Eq,PartialEq)]
pub(crate) enum DirectCredential{Configured(Identity),Stored(StoredTokenMetadata),Web(Identity)}
impl DirectCredential {
    pub(crate) fn user(&self)->&str{match self{Self::Configured(i)|Self::Web(i)=>&i.user,Self::Stored(m)=>m.owner_id()}}
    pub(crate) fn is_personal(&self)->bool{!matches!(self,Self::Configured(_))}
}
fn stored_gate_for(token:&VerifiedStoredToken<'_>,db:&Connection,path:&str,now:f64,stage:StoredHttpStage)->Result<(),NativeReadReply>{
    match token.observe_http_refusal(db,now,stage,path).map_err(|_|unavailable())?{
        StoredGateObservation::Observed(RestrictionRefusalObservation::NoRefusalObserved)=>Ok(()),
        StoredGateObservation::Observed(RestrictionRefusalObservation::Refused(error))=>Err(reply(error.status,error.error)),
        _=>Err(unavailable()),
    }
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum DirectStage{Post,Get,Delete,Patch}
fn stored_gate(token:&VerifiedStoredToken<'_>,db:&Connection,path:&str,now:f64,stage:DirectStage)->Result<(),NativeReadReply>{
    if stage==DirectStage::Get {
        stored_gate_for(token,db,path,now,StoredHttpStage::GetOuter)?;
        stored_gate_for(token,db,path,now,StoredHttpStage::GetAuthenticated)
    }else{stored_gate_for(token,db,path,now,match stage{DirectStage::Delete=>StoredHttpStage::DeleteOuter,DirectStage::Patch=>StoredHttpStage::PatchOuter,_=>StoredHttpStage::PostOuter})}
}
pub(super) fn read_credential(store:&ReadStore,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64)->Result<DirectCredential,NativeReadReply>{
    read_credential_for(store,policy,headers,path,now,DirectStage::Post)
}
pub(crate) fn read_expiring_owner_get_credential(store:&ReadStore,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64)->Result<DirectCredential,NativeReadReply>{
    if !crate::primary_write_transaction::expiring_owner_get_target(path)&&crate::primary_write_transaction::direct_phone_audio_target(path).is_none(){return Err(unavailable());}
    read_credential_for(store,policy,headers,path,now,DirectStage::Get)
}
pub(crate) fn read_delete_draft_credential(store:&ReadStore,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64)->Result<DirectCredential,NativeReadReply>{
    if crate::primary_write_transaction::direct_delete_draft_id(path).is_none(){return Err(unavailable());}
    read_credential_for(store,policy,headers,path,now,DirectStage::Delete)
}
pub(crate) fn read_patch_draft_credential(store:&ReadStore,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64)->Result<DirectCredential,NativeReadReply>{
    if crate::primary_write_transaction::direct_delete_draft_id(path).is_none(){return Err(unavailable());}
    read_credential_for(store,policy,headers,path,now,DirectStage::Patch)
}
pub(crate) fn read_local_create_credential(store:&ReadStore,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64)->Result<DirectCredential,NativeReadReply>{
    if path!="/v1/conversations"{return Err(unavailable());}
    read_credential_for(store,policy,headers,path,now,DirectStage::Post)
}
pub(crate) fn read_prepare_credential(store:&ReadStore,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64)->Result<DirectCredential,NativeReadReply>{
    if path!="/v1/messages/prepare"{return Err(unavailable());}
    read_credential_for(store,policy,headers,path,now,DirectStage::Post)
}
pub(crate) fn read_personal_send_credential(store:&ReadStore,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64)->Result<DirectCredential,NativeReadReply>{
    if crate::primary_write_transaction::personal_send_chat_id(path).is_none()&&crate::primary_write_transaction::direct_approve_draft_id(path).is_none()&&crate::primary_write_transaction::direct_reconcile_draft_id(path).is_none(){return Err(unavailable());}
    read_credential_for(store,policy,headers,path,now,DirectStage::Post)
}
pub(crate) fn read_local_read_credential(store:&ReadStore,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64)->Result<DirectCredential,NativeReadReply>{
    if crate::primary_write_transaction::local_read_chat_id(path).is_none(){return Err(unavailable());}
    read_credential_for(store,policy,headers,path,now,DirectStage::Post)
}
fn read_credential_for(store:&ReadStore,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64,stage:DirectStage)->Result<DirectCredential,NativeReadReply>{
    let resolved=store.observe_http_credentials(policy,headers,now,Some(ProxyRouteEligibility::Denied))
        .map_err(|_|unavailable())?.ok_or_else(||reply(401,"unauthorized"))?;
    match (resolved.origin(),resolved.principal()){
        (PrincipalOrigin::ConfiguredService,ObservedHttpCredential::Configured(owner))=>
            Ok(DirectCredential::Configured(Identity::configured(owner.current_identity(store).map_err(|_|unavailable())?))),
        (PrincipalOrigin::StoredBearer,ObservedHttpCredential::Stored(token))=>{
            stored_gate(token,&store.connection,path,now,stage)?;
            if !matches!(token.metadata().scope(),Scope::PersonalFull|Scope::OAuthUserio)&&!(stage==DirectStage::Get&&matches!(token.metadata().scope(),Scope::PersonalReadOnly)){return Err(reply(403,"forbidden"));}
            Ok(DirectCredential::Stored(token.metadata().clone()))
        }
        (PrincipalOrigin::WebSession,ObservedHttpCredential::Web(session))=>
            Identity::web(session).map(DirectCredential::Web).ok_or_else(unavailable),
        _=>Err(unavailable()),
    }
}
pub(super) fn same_writer_credential(tx:&Transaction<'_>,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64,expected:&DirectCredential)->Result<(),NativeReadReply>{
    same_writer_credential_for(tx,policy,headers,path,now,expected,DirectStage::Post)
}
pub(crate) fn same_writer_expiring_owner_get_credential(tx:&Transaction<'_>,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64,expected:&DirectCredential)->Result<(),NativeReadReply>{
    if !crate::primary_write_transaction::expiring_owner_get_target(path)&&crate::primary_write_transaction::direct_phone_audio_target(path).is_none(){return Err(unavailable());}
    same_writer_credential_for(tx,policy,headers,path,now,expected,DirectStage::Get)
}
pub(crate) fn same_writer_delete_draft_credential(tx:&Transaction<'_>,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64,expected:&DirectCredential)->Result<(),NativeReadReply>{
    if crate::primary_write_transaction::direct_delete_draft_id(path).is_none(){return Err(unavailable());}
    same_writer_credential_for(tx,policy,headers,path,now,expected,DirectStage::Delete)
}
pub(crate) fn same_writer_patch_draft_credential(tx:&Transaction<'_>,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64,expected:&DirectCredential)->Result<(),NativeReadReply>{
    if crate::primary_write_transaction::direct_delete_draft_id(path).is_none(){return Err(unavailable());}
    same_writer_credential_for(tx,policy,headers,path,now,expected,DirectStage::Patch)
}
pub(crate) fn same_writer_local_create_credential(tx:&Transaction<'_>,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64,expected:&DirectCredential)->Result<(),NativeReadReply>{
    if path!="/v1/conversations"{return Err(unavailable());}
    same_writer_credential_for(tx,policy,headers,path,now,expected,DirectStage::Post)
}
pub(crate) fn same_writer_prepare_credential(tx:&Transaction<'_>,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64,expected:&DirectCredential)->Result<(),NativeReadReply>{
    if path!="/v1/messages/prepare"{return Err(unavailable());}
    same_writer_credential_for(tx,policy,headers,path,now,expected,DirectStage::Post)
}
pub(crate) fn same_writer_personal_send_credential(tx:&Transaction<'_>,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64,expected:&DirectCredential)->Result<(),NativeReadReply>{
    if crate::primary_write_transaction::direct_approve_draft_id(path).is_none()&&crate::primary_write_transaction::direct_reconcile_draft_id(path).is_none()&&(crate::primary_write_transaction::personal_send_chat_id(path).is_none()||!expected.is_personal()){return Err(unavailable());}
    same_writer_credential_for(tx,policy,headers,path,now,expected,DirectStage::Post)
}
pub(crate) fn same_writer_local_read_credential(tx:&Transaction<'_>,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64,expected:&DirectCredential)->Result<(),NativeReadReply>{
    if crate::primary_write_transaction::local_read_chat_id(path).is_none(){return Err(unavailable());}
    same_writer_credential_for(tx,policy,headers,path,now,expected,DirectStage::Post)
}
fn same_writer_credential_for(tx:&Transaction<'_>,policy:&SelectedAuthStartup,headers:&[(&str,&str)],path:&str,now:f64,expected:&DirectCredential,stage:DirectStage)->Result<(),NativeReadReply>{
    let selected=RequestCredentialSelection::from_headers(headers);
    let authorization=selected.configured_authorization().map_err(|_|unavailable())?;
    match expected{
        DirectCredential::Configured(identity)=>{
            let actual=observe_configured_write_owner(tx,policy,authorization).map_err(|_|unavailable())?;
            if Identity::configured(&actual)!=*identity{return Err(unavailable());}
        }
        DirectCredential::Stored(metadata)=>{
            // Preserve the actual lazy configured→stored selection. Never
            // use an independently fabricated owner or MCP tool admission.
            if policy.match_service(authorization).map_err(|_|unavailable())?.is_some(){return Err(unavailable());}
            let bearer=selected.stored_bearer().map_err(|_|unavailable())?.ok_or_else(unavailable)?;
            let token=match_stored_bearer(tx,bearer,now).map_err(|_|unavailable())?.ok_or_else(unavailable)?;
            if token.metadata()!=metadata{return Err(unavailable());}
            stored_gate(&token,tx,path,now,stage)?;
        }
        DirectCredential::Web(identity)=>{
            if policy.match_service(authorization).map_err(|_|unavailable())?.is_some(){return Err(unavailable());}
            if let Some(bearer)=selected.stored_bearer().map_err(|_|unavailable())?{
                if match_stored_bearer(tx,bearer,now).map_err(|_|unavailable())?.is_some(){return Err(unavailable());}
            }
            let actual=observe_web_session_in_write_transaction(tx,selected.cookie_headers(),now);
            if Identity::web(&actual).as_ref()!=Some(identity){return Err(unavailable());}
        }
    }
    Ok(())
}
fn require_read(db:&Connection,user:&str)->Result<(),NativeReadReply>{
    validate_preference_schema(db).map_err(|_|unavailable())?;
    let value:Option<String>=db.query_row("SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key='capability:read' COLLATE BINARY",[user],|r|r.get(0)).optional().map_err(|_|unavailable())?;
    if !project_capability_status(value.as_deref()){return Err(reply(403,"read_capability_disabled"));}
    Ok(())
}
enum Request<'a>{
    Claim{worker:&'a str,lease:u64,after:i64,direct_only:bool},
    Transition{seq:i64,worker:&'a str,token:&'a str,action:Transition<'a>},
}
fn parse_body(route:WorkspaceClaimRoute,value:&Value)->Result<Request<'_>,NativeReadReply>{
    let invalid=||reply(400,"invalid workspace claim arguments");
    let fields=value.as_object().ok_or_else(invalid)?;
    let worker=fields.get("worker_id").and_then(Value::as_str).ok_or_else(invalid)?
        .trim_matches(|ch:char|ch.is_whitespace()||matches!(ch,'\u{001c}'..='\u{001f}'));
    if worker.is_empty()||worker.chars().count()>128{return Err(invalid());}
    let lease=||->Result<u64,NativeReadReply>{
        let seconds=match fields.get("lease_seconds"){None=>600,Some(v)=>v.as_u64().ok_or_else(invalid)?};
        if !(30..=3600).contains(&seconds){return Err(invalid());}
        Ok(seconds)
    };
    if route==WorkspaceClaimRoute::Claim{
        if fields.keys().any(|k|!matches!(k.as_str(),"worker_id"|"lease_seconds"|"after"|"telegram_direct_only")){return Err(invalid());}
        let after=match fields.get("after"){None=>0,Some(v)=>v.as_i64().filter(|x|*x>=0).ok_or_else(invalid)?};
        let direct_only=match fields.get("telegram_direct_only"){None=>false,Some(v)=>v.as_bool().ok_or_else(invalid)?};
        return Ok(Request::Claim{worker,lease:lease()?,after,direct_only});
    }
    let field=if matches!(route,WorkspaceClaimRoute::Renew(_)){"lease_seconds"}else{"detail"};
    if fields.keys().any(|k|!matches!(k.as_str(),"worker_id"|"lease_token")&&k.as_str()!=field){return Err(invalid());}
    let token=fields.get("lease_token").and_then(Value::as_str).filter(|s|s.starts_with("ucl_")).ok_or_else(invalid)?;
    let detail=||match fields.get("detail"){None|Some(Value::Null)=>Ok(None),Some(v)=>v.as_str().map(Some).ok_or_else(invalid)};
    let (seq,action)=match route{
        WorkspaceClaimRoute::Renew(seq)=>(seq,Transition::Renew{lease_seconds:lease()?}),
        WorkspaceClaimRoute::Complete(seq)=>(seq,Transition::Complete{detail:detail()?}),
        WorkspaceClaimRoute::Fail(seq)=>(seq,Transition::Fail{detail:detail()?}),
        _=>return Err(invalid()),
    };
    Ok(Request::Transition{seq,worker,token,action})
}
fn transition_error(error:TransitionError)->NativeReadReply{
    use TransitionError::*;
    match error{
        ClaimNotFound=>reply(400,"'workspace claim not found'"),
        OwnershipMismatch=>reply(409,"workspace claim ownership mismatch"),
        NotActive=>reply(400,"workspace claim is not active"),
        Expired=>reply(400,"workspace claim lease expired"),
        InvalidInput=>reply(400,"invalid workspace claim arguments"),
        ReadDenied=>reply(403,"read_capability_disabled"),
        _=>unavailable(),
    }
}
fn claim_error(error:AutomaticClaimError)->NativeReadReply{
    match error{
        AutomaticClaimError::InvalidInput=>reply(400,"invalid workspace claim arguments"),
        AutomaticClaimError::ReadDenied=>reply(403,"read_capability_disabled"),
        _=>unavailable(),
    }
}
enum Staged{Claim(StagedAutomaticClaim),Transition(StagedTransition)}

fn serve(pending:PendingPrimaryMcp<'_>,store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup)->Result<NativeReadReply,NativeReadReply>{
    let path=pending.head().raw_target().to_owned();
    let route=workspace_claim_route(&path).ok_or_else(||reply(404,"not found"))?;
    if pending.head().method()!="POST"{return Err(reply(405,"method not allowed"));}
    let owned:Vec<_>=pending.head().header_pairs().map(|(name,value)|(name.to_owned(),value.to_owned())).collect();
    let headers:Vec<_>=owned.iter().map(|(k,v)|(k.as_str(),v.as_str())).collect();
    let inbound=policy.empty_inbound_registration_witness().ok_or_else(unavailable)?;
    if !inbound.proves_no_inbound_match_for(policy){return Err(unavailable());}
    let expected_origin=format!("http://{}",headers.iter().find(|(k,_)|k.eq_ignore_ascii_case("host")).map(|(_,v)|*v).unwrap_or(""));
    if headers.iter().any(|(k,v)|k.eq_ignore_ascii_case("origin")&&!v.is_empty()&&*v!=expected_origin){return Err(reply(403,"forbidden"));}
    if !store.connection.is_readonly("main").map_err(|_|unavailable())?||!writer.is_autocommit(){return Err(unavailable());}
    let started=clock()?;
    let expected=read_credential(store,policy,&headers,&path,started)?;
    if read_credential(store,policy,&headers,&path,started)?!=expected{return Err(unavailable());}
    require_read(&store.connection,expected.user())?;
    let raw=pending.read_body().map_err(super::receive_refusal)?;
    let value:Value=serde_json::from_slice(raw.body()).map_err(|_|reply(400,"invalid JSON"))?;
    let request=parse_body(route,&value)?;
    let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|unavailable())?;
    let now=clock()?;
    same_writer_credential(&tx,policy,&headers,&path,now,&expected)?;
    let owner=AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
    require_read(&tx,owner.user_id())?;
    let staged=match request{
        Request::Claim{worker,lease,after,direct_only}=>Staged::Claim(stage_automatic_claim(&tx,&store.connection,&owner,ReadCapabilityFact::Enabled,worker,lease,after,direct_only,now).map_err(claim_error)?),
        Request::Transition{seq,worker,token,action}=>Staged::Transition(stage_transition(&tx,Some(&store.connection),&owner,ReadCapabilityFact::Enabled,seq,worker,token,action,now).map_err(transition_error)?),
    };
    let finished=clock()?;
    if finished<now{return Err(unavailable());}
    same_writer_credential(&tx,policy,&headers,&path,finished,&expected)?;
    require_read(&tx,owner.user_id())?;
    tx.commit().map_err(|_|unavailable())?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    let body=match staged{
        Staged::Claim(staged)=>match staged.verify_committed(writer,&store.connection,&owner).map_err(claim_error)?{
            None=>json!({"claimed":false}),
            Some(receipt)=>json!({"claimed":true,"event":receipt.event,"claim":{"event_seq":receipt.event_seq,
                "worker_id":receipt.worker_id,"lease_token":receipt.lease_token,"status":"claimed",
                "lease_expires_at":receipt.expires_at,"attempts":receipt.attempts}}),
        },
        Staged::Transition(staged)=>staged.verify_transition_committed(writer,&store.connection,&owner).map_err(transition_error)?,
    };
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    require_read(&store.connection,owner.user_id())?;
    Ok(NativeReadReply{status:200,body})
}
pub(super) fn serve_workspace_claim(pending:PendingPrimaryMcp<'_>,store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup)->NativeReadReply{
    serve(pending,store,writer,policy).unwrap_or_else(|r|r)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn direct_rest_shapes_and_legacy_permission_conflict(){
        let value=json!({"worker_id":"worker"});
        let got=parse_body(WorkspaceClaimRoute::Claim,&value).unwrap_or_else(|_|panic!("claim fixture"));
        assert!(matches!(got,Request::Claim{worker:"worker",lease:600,after:0,direct_only:false}));
        let value=json!({"worker_id":"worker","lease_token":"ucl_fixture","detail":"done"});
        let got=parse_body(WorkspaceClaimRoute::Complete(7),&value).unwrap_or_else(|_|panic!("transition fixture"));
        assert!(matches!(got,Request::Transition{seq:7,action:Transition::Complete{detail:Some("done")},..}));
        assert_eq!(transition_error(TransitionError::OwnershipMismatch).status,409);
        assert_eq!(transition_error(TransitionError::Expired).status,400);
        assert!(parse_body(WorkspaceClaimRoute::Claim,&json!({"worker_id":"w","automatic":false})).is_err());
    }
}
