//! Existing automatic workspace.claim raw MCP operation. The only caller
//! has the activated writer and actual verified retained principal pair.
use super::{activated_effect::WriteRefusal,PrimaryPrincipalPair,PrimaryWriteOperation};
use crate::{
    auth_startup_config::SelectedAuthStartup,
    primary_write_transaction::{execute_configured_write,execute_stored_write,PrimaryWriteError},
    workspace_chat_policy::ReadCapabilityFact,
    workspace_chat_policy_reader::{
        automatic_claim::{stage_automatic_claim,AutomaticClaimError,StagedAutomaticClaim},
        automatic_claim_context::project_mcp_claim_event,
        claim_transition::{stage_transition,StagedTransition,Transition,TransitionError},
    },
    AdmittedOwner,ReadStore,
};
use rusqlite::Connection;
use serde_json::{json,Value};

pub(super) struct ClaimRequest<'a>{worker:&'a str,lease_seconds:u64,after:i64,direct_only:bool}
pub(super) fn parse_claim(args:&Value)->Result<ClaimRequest<'_>,WriteRefusal>{
    use WriteRefusal::Unavailable;
    let fields=args.as_object().ok_or(Unavailable)?;
    if fields.keys().any(|key|!matches!(key.as_str(),"worker_id"|"lease_seconds"|"after"|"telegram_direct_only")){
        return Err(Unavailable);
    }
    let worker=fields.get("worker_id").and_then(Value::as_str).ok_or(Unavailable)?
        .trim_matches(|ch:char|ch.is_whitespace()||matches!(ch,'\u{001c}'..='\u{001f}'));
    if worker.is_empty()||worker.chars().count()>128{return Err(Unavailable);}
    let lease_seconds=match fields.get("lease_seconds"){None=>600,Some(v)=>v.as_u64().ok_or(Unavailable)?};
    if !(30..=3600).contains(&lease_seconds){return Err(Unavailable);}
    let after=match fields.get("after"){None=>0,Some(v)=>v.as_i64().ok_or(Unavailable)?};
    if after<0{return Err(Unavailable);}
    let direct_only=match fields.get("telegram_direct_only"){None=>false,Some(v)=>v.as_bool().ok_or(Unavailable)?};
    Ok(ClaimRequest{worker,lease_seconds,after,direct_only})
}
enum ClaimWriteError{Admission(PrimaryWriteError),Effect(AutomaticClaimError),Transition(TransitionError),Storage(rusqlite::Error)}
impl From<PrimaryWriteError> for ClaimWriteError{fn from(e:PrimaryWriteError)->Self{Self::Admission(e)}}
impl From<AutomaticClaimError> for ClaimWriteError{fn from(e:AutomaticClaimError)->Self{Self::Effect(e)}}
impl From<TransitionError> for ClaimWriteError{fn from(e:TransitionError)->Self{Self::Transition(e)}}
impl From<rusqlite::Error> for ClaimWriteError{fn from(e:rusqlite::Error)->Self{Self::Storage(e)}}
fn refusal(error:ClaimWriteError)->WriteRefusal{
    match error{
        ClaimWriteError::Admission(PrimaryWriteError::ReadDisabled)=>WriteRefusal::ReadDisabled,
        _=>WriteRefusal::Unavailable,
    }
}
pub(super) fn execute(
    writer:&mut Connection,store:&ReadStore,policy:&SelectedAuthStartup,
    pair:&PrimaryPrincipalPair<'_,'_>,authorization:&str,args:&Value,
    mut clock:impl FnMut()->f64,
)->Result<Value,WriteRefusal>{
    use WriteRefusal::Unavailable;
    let request=parse_claim(args)?;
    let op=PrimaryWriteOperation::WorkspaceClaim;
    let staged:StagedAutomaticClaim=match pair{
        PrimaryPrincipalPair::Stored(outer,inner)=>{
            let bearer=crate::bearer_header_text::stored_bearer_text(authorization).ok_or(Unavailable)?;
            execute_stored_write(writer,bearer,outer,inner,op,&mut clock,|tx,owner,now|->Result<_,ClaimWriteError>{
                Ok(stage_automatic_claim(tx,&store.connection,owner,ReadCapabilityFact::Enabled,request.worker,request.lease_seconds,request.after,request.direct_only,now)?)
            })
        }
        PrimaryPrincipalPair::Configured(outer,inner)=>{
            execute_configured_write(writer,policy,authorization,store,outer,inner,op,&mut clock,|tx,owner,now|->Result<_,ClaimWriteError>{
                Ok(stage_automatic_claim(tx,&store.connection,owner,ReadCapabilityFact::Enabled,request.worker,request.lease_seconds,request.after,request.direct_only,now)?)
            })
        }
    }.map_err(refusal)?;
    // The existing write helper committed its immediate transaction only
    // after rechecking the actual bearer and read capability. Reobserve
    // principal at the retained reader before returning exact lease receipt.
    let observed=clock();if !observed.is_finite(){return Err(Unavailable);}
    let uid=pair.current_write_owner(store,observed,op).map_err(|_|Unavailable)?;
    let owner=AdmittedOwner::from_admission(&uid).ok_or(Unavailable)?;
    let durable=staged.verify_committed(writer,&store.connection,&owner).map_err(|_|Unavailable)?;
    let finished=clock();if !finished.is_finite()||finished<observed||pair.current_write_owner(store,finished,op).map_err(|_|Unavailable)?!=uid{return Err(Unavailable);}
    Ok(match durable{
        None=>json!({"ok":true,"claimed":false}),
        Some(receipt)=>json!({"ok":true,"claimed":true,
            "event":project_mcp_claim_event(receipt.event).map_err(|_|Unavailable)?,
            "claim":{"event_seq":receipt.event_seq,"worker_id":receipt.worker_id,"lease_token":receipt.lease_token,
            "status":"claimed","lease_expires_at":receipt.expires_at,"attempts":receipt.attempts}}),
    })
}

pub(super) struct TransitionRequest<'a>{seq:i64,worker:&'a str,token:&'a str,action:Transition<'a>}
pub(super) fn parse_transition(op:PrimaryWriteOperation,args:&Value)->Result<TransitionRequest<'_>,WriteRefusal>{
    use WriteRefusal::Unavailable;
    let fields=args.as_object().ok_or(Unavailable)?;
    let allowed=match op{
        PrimaryWriteOperation::WorkspaceRenew=>"lease_seconds",
        PrimaryWriteOperation::WorkspaceComplete|PrimaryWriteOperation::WorkspaceFail=>"detail",
        _=>return Err(Unavailable),
    };
    if fields.keys().any(|key|!matches!(key.as_str(),"event_seq"|"worker_id"|"lease_token")&&key.as_str()!=allowed){return Err(Unavailable);}
    let seq=fields.get("event_seq").and_then(Value::as_i64).filter(|x|*x>0).ok_or(Unavailable)?;
    let worker=fields.get("worker_id").and_then(Value::as_str).ok_or(Unavailable)?
        .trim_matches(|ch:char|ch.is_whitespace()||matches!(ch,'\u{001c}'..='\u{001f}'));
    if worker.is_empty()||worker.chars().count()>128{return Err(Unavailable);}
    let token=fields.get("lease_token").and_then(Value::as_str).filter(|s|s.starts_with("ucl_")).ok_or(Unavailable)?;
    let action=match op{
        PrimaryWriteOperation::WorkspaceRenew=>{
            let lease_seconds=match fields.get("lease_seconds"){None=>600,Some(v)=>v.as_u64().ok_or(Unavailable)?};
            if !(30..=3600).contains(&lease_seconds){return Err(Unavailable);}
            Transition::Renew{lease_seconds}
        }
        PrimaryWriteOperation::WorkspaceComplete|PrimaryWriteOperation::WorkspaceFail=>{
            let detail=match fields.get("detail"){None=>None,Some(v)=>Some(v.as_str().ok_or(Unavailable)?)};
            if op==PrimaryWriteOperation::WorkspaceComplete{Transition::Complete{detail}}else{Transition::Fail{detail}}
        }
        _=>return Err(Unavailable),
    };
    Ok(TransitionRequest{seq,worker,token,action})
}
fn known_transition_failure(error:&TransitionError)->Option<Value>{
    use TransitionError::*;
    let (message,retry,next)=match error{
        ClaimNotFound=>("workspace claim not found",true,"Fix the reported argument and call the same tool again."),
        OwnershipMismatch=>("workspace claim ownership mismatch",false,"Use an account or token with the required permission."),
        NotActive=>("workspace claim is not active",true,"Fix the reported argument and call the same tool again."),
        Expired=>("workspace claim lease expired",true,"Fix the reported argument and call the same tool again."),
        _=>return None,
    };
    Some(json!({"ok":false,"error":message,"retry_allowed":retry,"next_step":next}))
}
pub(super) fn execute_transition(
    writer:&mut Connection,store:&ReadStore,policy:&SelectedAuthStartup,
    pair:&PrimaryPrincipalPair<'_,'_>,authorization:&str,op:PrimaryWriteOperation,args:&Value,
    mut clock:impl FnMut()->f64,
)->Result<Value,WriteRefusal>{
    use WriteRefusal::Unavailable;
    let request=parse_transition(op,args)?;
    let result:Result<StagedTransition,ClaimWriteError>=match pair{
        PrimaryPrincipalPair::Stored(outer,inner)=>{
            let bearer=crate::bearer_header_text::stored_bearer_text(authorization).ok_or(Unavailable)?;
            execute_stored_write(writer,bearer,outer,inner,op,&mut clock,|tx,owner,now|->Result<_,ClaimWriteError>{
                Ok(stage_transition(tx,Some(&store.connection),owner,ReadCapabilityFact::Enabled,request.seq,request.worker,request.token,request.action,now)?)
            })
        }
        PrimaryPrincipalPair::Configured(outer,inner)=>{
            execute_configured_write(writer,policy,authorization,store,outer,inner,op,&mut clock,|tx,owner,now|->Result<_,ClaimWriteError>{
                Ok(stage_transition(tx,Some(&store.connection),owner,ReadCapabilityFact::Enabled,request.seq,request.worker,request.token,request.action,now)?)
            })
        }
    };
    let staged=match result{
        Ok(staged)=>staged,
        Err(ClaimWriteError::Transition(error))=>return known_transition_failure(&error).ok_or(Unavailable),
        Err(error)=>return Err(refusal(error)),
    };
    let observed=clock();if !observed.is_finite(){return Err(Unavailable);}
    let uid=pair.current_write_owner(store,observed,op).map_err(|_|Unavailable)?;
    let owner=AdmittedOwner::from_admission(&uid).ok_or(Unavailable)?;
    let response=staged.verify_transition_committed(writer,&store.connection,&owner).map_err(|_|Unavailable)?;
    let finished=clock();if !finished.is_finite()||finished<observed||pair.current_write_owner(store,finished,op).map_err(|_|Unavailable)?!=uid{return Err(Unavailable);}
    Ok(response)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_existing_claim_defaults_and_invalid_modes(){
        let args=json!({"worker_id":" worker "});
        let got=parse_claim(&args).unwrap_or_else(|_|panic!("valid default claim"));
        assert_eq!((got.worker,got.lease_seconds,got.after,got.direct_only),("worker",600,0,false));
        let args=json!({"worker_id":"w","lease_seconds":30,"after":3,"telegram_direct_only":true});
        let got=parse_claim(&args).unwrap_or_else(|_|panic!("valid claim"));
        assert_eq!((got.worker,got.lease_seconds,got.after,got.direct_only),("w",30,3,true));
        for args in [json!({"worker_id":"w","automatic":false}),json!({"worker_id":" "}),json!({"worker_id":"w","lease_seconds":29}),json!({"worker_id":"w","lease_seconds":true}),json!({"worker_id":"w","after":-1}),json!({"worker_id":"w","telegram_direct_only":1})]{
            assert!(parse_claim(&args).is_err());
        }
    }
    #[test]
    fn exact_existing_transition_arguments_and_stale_refusal_shapes(){
        let args=json!({"event_seq":7,"worker_id":"w","lease_token":"ucl_fixture"});
        let req=parse_transition(PrimaryWriteOperation::WorkspaceRenew,&args).unwrap_or_else(|_|panic!("valid renew"));
        assert!(matches!(req.action,Transition::Renew{lease_seconds:600}));
        assert_eq!(req.seq,7);
        let args=json!({"event_seq":7,"worker_id":"w","lease_token":"ucl_fixture","detail":"done"});
        assert!(matches!(parse_transition(PrimaryWriteOperation::WorkspaceComplete,&args).unwrap_or_else(|_|panic!("valid complete")).action,Transition::Complete{detail:Some("done")}));
        assert!(parse_transition(PrimaryWriteOperation::WorkspaceRenew,&args).is_err());
        assert!(parse_transition(PrimaryWriteOperation::WorkspaceFail,&json!({"event_seq":7,"worker_id":"w","lease_token":"wrong"})).is_err());
        assert_eq!(known_transition_failure(&TransitionError::OwnershipMismatch).unwrap()["retry_allowed"],false);
        assert_eq!(known_transition_failure(&TransitionError::Expired).unwrap()["error"],"workspace claim lease expired");
    }

}
