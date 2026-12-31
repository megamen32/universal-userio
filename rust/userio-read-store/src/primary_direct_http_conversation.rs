//! Actual direct HTTP ordinary conversation detail with owner expiry and readback.
use super::*;

/// Direct REST raw target is a single exact ordinary conversation segment.
pub(crate) fn ordinary_rest_conversation_id(raw: &str) -> Option<&str> {
    let path = raw.split_once('?').map_or(raw, |(path, _)| path);
    path.strip_prefix("/v1/conversations/").filter(|id| {
        !id.is_empty()
            && id.len() <= 512
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:%".contains(&b))
            && !matches!(*id, "." | "..")
    })
}
fn phone_history_id(raw:&str)->Option<&str>{
    let path=raw.split_once('?').map_or(raw,|(path,_)|path);
    ordinary_rest_conversation_id(path.strip_suffix("/phone-history")?)
}
pub(crate) fn expiring_owner_get_target(raw: &str) -> bool {
    matches!(
        raw.split_once('?').map_or(raw, |(path, _)| path),
        "/v1/drafts/pending" | "/v1/drafts/status"
    ) || ordinary_rest_conversation_id(raw).is_some() || phone_history_id(raw).is_some()
}
fn status_arguments(raw: &str) -> Result<serde_json::Value, crate::NativeReadReply> {
    use serde_json::{json, Map, Value};
    let error = |status, reason: &str| crate::NativeReadReply {
        status,
        body: if status == 409 {
            json!({"ok":false,"error":reason})
        } else {
            json!({"error":reason})
        },
    };
    let parsed = crate::private_read_target::parse_read_target(raw)
        .map_err(|_| error(400, "invalid_draft_status_query"))?;
    let mut fields = Map::new();
    for (key, value) in parsed.query_pairs() {
        if value.is_empty() {
            continue;
        }
        if fields
            .insert(key.to_owned(), Value::String(value.to_owned()))
            .is_some()
        {
            return Err(error(400, "invalid_draft_status_query"));
        }
    }
    Ok(Value::Object(fields))
}
fn validate_status_arguments(
    args: &serde_json::Value,
) -> Result<crate::primary_draft_status::DraftStatusQuery<'_>, crate::NativeReadReply> {
    use serde_json::json;
    let error = |reason: &str| crate::NativeReadReply {
        status: 409,
        body: json!({"ok":false,"error":reason}),
    };
    let fields = args
        .as_object()
        .ok_or_else(|| error("invalid_draft_status_arguments"))?;
    if fields
        .keys()
        .any(|key| !matches!(key.as_str(), "conversation_id" | "draft_id" | "request_id"))
    {
        return Err(error("invalid_draft_status_arguments"));
    }
    let cid = fields
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty());
    let id = fields
        .get("draft_id")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty());
    let request = fields
        .get("request_id")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty());
    if cid.is_none() || id.is_some() == request.is_some() {
        return Err(error("exact_chat_and_draft_or_request_required"));
    }
    if request.is_some() {
        return crate::primary_draft_status::parse_status_query(args)
            .map_err(|_| error("request_id_required"));
    }
    crate::primary_draft_status::parse_status_query(args).map_err(|_| error("invalid_draft_id"))
}
pub(crate) fn serve_direct_http_expiring_owner_get(
    store: &ReadStore,
    writer: &mut Connection,
    policy: &SelectedAuthStartup,
    raw: &str,
    headers: &[(&str, &str)],
) -> crate::NativeReadReply {
    use crate::{
        read_expiring_owner_get_credential, same_writer_expiring_owner_get_credential,
        NativeReadReply,
    };
    use serde_json::json;
    let refusal = |status, error: &str| NativeReadReply {
        status,
        body: json!({"error":error}),
    };
    let unavailable = || refusal(503, "conversation detail unavailable");
    let mut run = || -> Result<NativeReadReply, NativeReadReply> {
        if !expiring_owner_get_target(raw) {
            return Err(refusal(404, "not found"));
        }
        let id = ordinary_rest_conversation_id(raw);
        let phone=phone_history_id(raw).map(crate::private_read_target::decode_path);
        let path = raw.split_once('?').map_or(raw, |(path, _)| path);
        let witness = policy
            .empty_inbound_registration_witness()
            .ok_or_else(unavailable)?;
        if !witness.proves_no_inbound_match_for(policy) {
            return Err(unavailable());
        }
        let origin = format!(
            "http://{}",
            headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("host"))
                .map(|(_, v)| *v)
                .unwrap_or("")
        );
        if headers.iter().any(|(k, v)| {
            (k.eq_ignore_ascii_case("origin") && !v.is_empty() && *v != origin)
                || k.eq_ignore_ascii_case("Forwarded")
                || k.eq_ignore_ascii_case("X-Forwarded-Proto")
        }) {
            return Err(refusal(403, "forbidden"));
        }
        if !store
            .connection
            .is_readonly("main")
            .map_err(|_| unavailable())?
            || !writer.is_autocommit()
        {
            return Err(unavailable());
        }
        let clock = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .map_err(|_| unavailable())
        };
        let started = clock()?;
        let expected = read_expiring_owner_get_credential(store, policy, headers, path, started)?;
        if read_expiring_owner_get_credential(store, policy, headers, path, started)? != expected {
            return Err(unavailable());
        }
        let owner = AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
        let status_args = if path == "/v1/drafts/status" {
            Some(status_arguments(raw)?)
        } else {
            None
        };
        let read = |db: &Connection| {
            operation_capability_enabled(
                db,
                owner.user_id(),
                if status_args.is_some() {
                    PrimaryWriteOperation::DraftStatus
                } else {
                    PrimaryWriteOperation::ConversationGet
                },
            )
            .map_err(|_| unavailable())
            .and_then(|enabled| {
                if enabled {
                    Ok(())
                } else {
                    if status_args.is_some() {
                        Err(NativeReadReply {
                            status: 409,
                            body: json!({"ok":false,"error":"send_capability_disabled"}),
                        })
                    } else {
                        Err(refusal(403, "read_capability_disabled"))
                    }
                }
            })
        };
        read(&store.connection)?;
        // Legacy phone history reads the page before invoking conversation()
        // (which expires drafts), so invalid cursors must not trigger expiry.
        let phone_query=if phone.is_some(){
            let parsed=crate::private_read_target::parse_read_target(raw).map_err(|_|refusal(400,"invalid phone history cursor"))?;
            Some(crate::read_contract::parse_query(&parsed.query_pairs()).map_err(|error|refusal(error.status,&error.error))?)
        }else{None};
        let phone_page=|id:&str,query:&crate::read_contract::PhoneHistoryQuery|{
            let page=store.phone_history_page(&owner,id,&query.before_message_id,i64::from(query.limit));
            let canonical=page.as_ref().map(|p|p.conversation_id.clone()).unwrap_or_default();
            let response=crate::phone_history_response::project_phone_history_response(query,&canonical,page);
            NativeReadReply{status:response.status,body:response.body}
        };
        let before_phone=if let (Some(id),Some(query))=(phone.as_deref(),phone_query.as_ref()){
            let reply=phone_page(id,query);
            if reply.status!=200{return Err(reply);}
            Some(reply.body)
        }else{None};
        let status_query = status_args
            .as_ref()
            .map(validate_status_arguments)
            .transpose()?;
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| unavailable())?;
        let now = clock()?;
        same_writer_expiring_owner_get_credential(&tx, policy, headers, path, now, &expected)?;
        read(&tx)?;
        // Actual direct GET owner-wide legacy expiry, on the same already
        // admitted transaction. No fabricated MCP credential or tool receipt.
        stage_owner_expiry(&tx, &AdmittedDraftExpiry { owner: &owner }, &owner, now)
            .map_err(|_| unavailable())?;
        // A selected phone archive lookup shares the actual immediate writer
        // transaction with the durable claim and scoped live-message check.
        // Only exact claim-free historical SSH receipts may supply metadata;
        // an unclaimed, authoritatively absent fixed directory omits metadata.
        // Unproven ownership remains unavailable, no invented absence.
        let mut phone_audio=Vec::new();
        if let (Some(id),Some(page))=(phone.as_deref(),before_phone.as_ref()){
            for (position,message) in page["messages"].as_array().ok_or_else(unavailable)?.iter().enumerate(){
                if let Some(Some(audio))=crate::call_audio_projection::read_history_recording_if_possible("phone",message,||
                    crate::phone_archive_read::read_history_recording(&tx,&owner,id,message)).map_err(|_|unavailable())?{
                    phone_audio.push((position,audio));
                }
            }
        }
        // Full phone conversation uses the same legacy local detail
        // projection and archive evidence, with raw page readback outside
        // the transaction after the owner-wide expiry.
        let mut phone_detail=None;
        if let Some(id)=id{
            if crate::conversation_identity::lookup_conversation_identity(&tx,&owner,id).map_err(|_|unavailable())?.is_some_and(|identity|identity.source=="phone"){
                let detail=crate::ordinary_stored_history::enrichment::completion::direct_local_created_projection_in_snapshot(&tx,&owner,id).map_err(|_|unavailable())?.ok_or_else(unavailable)?;
                for(position,message) in detail["messages"].as_array().ok_or_else(unavailable)?.iter().enumerate(){
                    if let Some(Some(audio))=crate::call_audio_projection::read_history_recording_if_possible("phone",message,||
                        crate::phone_archive_read::read_history_recording(&tx,&owner,id,message)).map_err(|_|unavailable())?{
                        phone_audio.push((position,audio));
                    }
                }
                phone_detail=Some(detail);
            }
        }
        let staged_status = status_query
            .as_ref()
            .map(|query| crate::primary_draft_status::read_status_after_expiry(&tx, &owner, query))
            .transpose()
            .map_err(|_| unavailable())?;
        same_writer_expiring_owner_get_credential(&tx, policy, headers, path, clock()?, &expected)?;
        read(&tx)?;
        tx.commit().map_err(|_| unavailable())?;
        if read_expiring_owner_get_credential(store, policy, headers, path, clock()?)? != expected {
            return Err(unavailable());
        }
        read(&store.connection)?;
        if let (Some(query), Some(staged)) = (status_query.as_ref(), staged_status) {
            let snapshot = store
                .connection
                .unchecked_transaction()
                .map_err(|_| unavailable())?;
            let observed =
                crate::primary_draft_status::read_status_after_expiry(&snapshot, &owner, query)
                    .map_err(|_| unavailable())?;
            if observed != staged {
                return Err(unavailable());
            }
            snapshot.commit().map_err(|_| unavailable())?;
            if read_expiring_owner_get_credential(store, policy, headers, path, clock()?)?
                != expected
            {
                return Err(unavailable());
            }
            read(&store.connection)?;
            if staged["ok"] == true {
                return Ok(NativeReadReply {
                    status: 200,
                    body: staged["draft"].clone(),
                });
            }
            return Ok(NativeReadReply {
                status: 409,
                body: staged,
            });
        }
        if let (Some(id),Some(query),Some(expected_page))=(phone.as_deref(),phone_query.as_ref(),before_phone){
            let mut observed=phone_page(id,query);
            if observed.status!=200||observed.body!=expected_page{return Err(unavailable());}
            if read_expiring_owner_get_credential(store,policy,headers,path,clock()?)?!=expected{return Err(unavailable());}
            read(&store.connection)?;
            let messages=observed.body["messages"].as_array_mut().ok_or_else(unavailable)?;
            for(position,audio) in phone_audio{
                if messages.get_mut(position).and_then(serde_json::Value::as_object_mut).ok_or_else(unavailable)?.insert("call_audio".into(),audio).is_some(){return Err(unavailable());}
            }
            return Ok(observed);
        }
        if let (Some(id),Some(expected_detail))=(id,phone_detail){
            let snapshot=store.connection.unchecked_transaction().map_err(|_|unavailable())?;
            let mut observed=crate::ordinary_stored_history::enrichment::completion::direct_local_created_projection_in_snapshot(&snapshot,&owner,id).map_err(|_|unavailable())?.ok_or_else(unavailable)?;
            if observed!=expected_detail{return Err(unavailable());}
            snapshot.commit().map_err(|_|unavailable())?;
            if read_expiring_owner_get_credential(store,policy,headers,path,clock()?)?!=expected{return Err(unavailable());}
            read(&store.connection)?;
            let messages=observed["messages"].as_array_mut().ok_or_else(unavailable)?;
            for(position,audio) in phone_audio{
                if messages.get_mut(position).and_then(serde_json::Value::as_object_mut).ok_or_else(unavailable)?.insert("call_audio".into(),audio).is_some(){return Err(unavailable());}
            }
            return Ok(NativeReadReply{status:200,body:observed});
        }
        let body=match id{
            Some(id)=>crate::ordinary_stored_history::enrichment::completion::direct_http_ordinary_projection(store,&owner,id).map_err(|_|unavailable())?,
            None=>Some(crate::pending_draft_list::direct_http_pending_projection(store,&owner,raw).map_err(|_|unavailable())?),
        };
        if read_expiring_owner_get_credential(store, policy, headers, path, clock()?)? != expected {
            return Err(unavailable());
        }
        read(&store.connection)?;
        Ok(match body {
            Some(body) => NativeReadReply { status: 200, body },
            None => refusal(404, "conversation not found"),
        })
    };
    run().unwrap_or_else(|r| r)
}

/// Existing finite owner download route: exact path, no request-supplied
/// filesystem name. The decoded identifiers still require actual DB ownership.
pub(crate) fn direct_phone_audio_target(raw:&str)->Option<(&str,&str,&str)>{
    let path=raw.split_once('?').map_or(raw,|(path,_)|path);
    let mut parts=path.strip_prefix("/v1/conversations/")?.split('/');
    let cid=parts.next()?;if parts.next()? != "call-audio"{return None;}
    let message=parts.next()?;let track=parts.next()?;
    if parts.next().is_some()||cid.is_empty()||message.is_empty()||cid.len()>512||message.len()>512||!matches!(track,"caller"|"assistant"){return None;}
    Some((cid,message,track))
}
pub(crate) fn serve_direct_phone_audio(store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup,raw:&str,headers:&[(&str,&str)])
    ->Result<crate::phone_archive_read::NativePhoneAudioStream,(crate::NativeReadReply,Option<u64>)>{
    use crate::{read_expiring_owner_get_credential,same_writer_expiring_owner_get_credential,NativeReadReply,phone_archive_read::{prepare_v1_stream,AudioStreamError}};
    use serde_json::json;
    use rusqlite::OptionalExtension;
    let refusal=|status,error:&str| (NativeReadReply{status,body:json!({"error":error})},None);
    let unavailable=||refusal(503,"call recording unavailable");
    let (cid,message,track)=direct_phone_audio_target(raw).ok_or_else(||refusal(404,"not found"))?;
    let cid=crate::private_read_target::decode_path(cid);let message=crate::private_read_target::decode_path(message);
    let path=raw.split_once('?').map_or(raw,|(path,_)|path);
    let witness=policy.empty_inbound_registration_witness().ok_or_else(unavailable)?;
    if !witness.proves_no_inbound_match_for(policy){return Err(unavailable());}
    let origin=format!("http://{}",headers.iter().find(|(k,_)|k.eq_ignore_ascii_case("host")).map(|(_,v)|*v).unwrap_or(""));
    if headers.iter().any(|(k,v)|(k.eq_ignore_ascii_case("origin")&&!v.is_empty()&&*v!=origin)||k.eq_ignore_ascii_case("Forwarded")||k.eq_ignore_ascii_case("X-Forwarded-Proto")){return Err(refusal(403,"forbidden"));}
    if !store.connection.is_readonly("main").map_err(|_|unavailable())?||!writer.is_autocommit(){return Err(unavailable());}
    let clock=||std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_secs_f64()).map_err(|_|unavailable());
    let credential=|now|read_expiring_owner_get_credential(store,policy,headers,path,now).map_err(|r|(r,None));
    let expected=credential(clock()?)?;
    let owner=AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
    // The existing audio route requires download, not read. No expansion
    // of other read operations or conversion to an MCP principal.
    let download=|db:&Connection|{
        if crate::owner_read_router::observed_direct_capabilities(db,owner.user_id()).map_err(|_|unavailable())?.download(){Ok(())}
        else{Err(refusal(403,"download_capability_disabled"))}
    };
    download(&store.connection)?;
    let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|unavailable())?;
    let now=clock()?;
    same_writer_expiring_owner_get_credential(&tx,policy,headers,path,now,&expected).map_err(|r|(r,None))?;
    download(&tx)?;
    stage_owner_expiry(&tx,&AdmittedDraftExpiry{owner:&owner},&owner,now).map_err(|_|unavailable())?;
    let current=crate::conversation_identity::lookup_conversation_identity(&tx,&owner,&cid).map_err(|_|unavailable())?.ok_or_else(||refusal(404,"call recording not found"))?;
    if current.source!="phone"{return Err(unavailable());}
    let live=tx.query_row("SELECT sender,body,direction,received_at FROM messages WHERE user_id=?1 AND conversation_id=?2 AND source='phone' AND message_id=?3 AND deleted_at IS NULL",rusqlite::params![owner.user_id(),current.id,message],|row|Ok(json!({"source":"phone","message_id":message,"sender":row.get::<_,String>(0)?,"body":row.get::<_,String>(1)?,"direction":row.get::<_,String>(2)?,"received_at":row.get::<_,f64>(3)?}))).optional().map_err(|_|unavailable())?.ok_or_else(||refusal(404,"call recording not found"))?;
    if !crate::call_audio_projection::eligible_message("phone",&live){return Err(refusal(404,"call recording not found"));}
    let range=headers.iter().find(|(k,_)|k.eq_ignore_ascii_case("range")).map(|(_,v)|*v);
    let prepared=prepare_v1_stream(&tx,&owner,&cid,&live,track,range).map_err(|error|match error{
        AudioStreamError::Unavailable=>unavailable(),
        AudioStreamError::Unsatisfiable(size)=>(NativeReadReply{status:416,body:json!({"error":"unsatisfiable range"})},Some(size)),
    });
    if matches!(&prepared,Err((reply,None)) if reply.status==503){return prepared;}
    same_writer_expiring_owner_get_credential(&tx,policy,headers,path,clock()?,&expected).map_err(|r|(r,None))?;
    download(&tx)?;tx.commit().map_err(|_|unavailable())?;
    if credential(clock()?)?!=expected{return Err(unavailable());}
    download(&store.connection)?;
    let observed=crate::conversation_identity::lookup_conversation_identity(&store.connection,&owner,&cid).map_err(|_|unavailable())?.ok_or_else(unavailable)?;
    if observed!=current{return Err(unavailable());}
    let readback=store.connection.query_row("SELECT sender,body,direction,received_at FROM messages WHERE user_id=?1 AND conversation_id=?2 AND source='phone' AND message_id=?3 AND deleted_at IS NULL",rusqlite::params![owner.user_id(),current.id,message],|row|Ok(json!({"source":"phone","message_id":message,"sender":row.get::<_,String>(0)?,"body":row.get::<_,String>(1)?,"direction":row.get::<_,String>(2)?,"received_at":row.get::<_,f64>(3)?}))).map_err(|_|unavailable())?;
    if readback!=live{return Err(unavailable());}
    prepared
}
/// Exact legacy HTTP DELETE only (no implicit deletion during GET or POST).
pub(crate) fn direct_delete_draft_id(raw:&str)->Option<&str>{
    let path=raw.split_once('?').map_or(raw,|(path,_)|path);
    path.strip_prefix("/v1/drafts/").map(|id|id.trim_matches('/')).filter(|id|id.len()<=256&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.:%/".contains(&b)))
}
pub(crate) fn serve_direct_http_delete_draft(
    store: &ReadStore,
    writer: &mut Connection,
    policy: &SelectedAuthStartup,
    raw: &str,
    headers: &[(&str, &str)],
) -> crate::NativeReadReply {
    use crate::{
        draft_delete_store::{delete_draft_in_transaction, DraftDeleteStoreError},
        read_delete_draft_credential, same_writer_delete_draft_credential, NativeReadReply,
    };
    use serde_json::json;
    let refusal = |status, error: &str| NativeReadReply {
        status,
        body: json!({"error":error}),
    };
    let unavailable = || refusal(503, "draft writer unavailable");
    let mut run = || -> Result<NativeReadReply, NativeReadReply> {
        let id = direct_delete_draft_id(raw).ok_or_else(|| refusal(404, "not found"))?;
        let path = raw.split_once('?').map_or(raw, |(path, _)| path);
        let witness = policy
            .empty_inbound_registration_witness()
            .ok_or_else(unavailable)?;
        if !witness.proves_no_inbound_match_for(policy) {
            return Err(unavailable());
        }
        let origin = format!(
            "http://{}",
            headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("host"))
                .map(|(_, v)| *v)
                .unwrap_or("")
        );
        if headers.iter().any(|(k, v)| {
            (k.eq_ignore_ascii_case("origin") && !v.is_empty() && *v != origin)
                || k.eq_ignore_ascii_case("Forwarded")
                || k.eq_ignore_ascii_case("X-Forwarded-Proto")
        }) {
            return Err(refusal(403, "forbidden"));
        }
        if !store
            .connection
            .is_readonly("main")
            .map_err(|_| unavailable())?
            || !writer.is_autocommit()
        {
            return Err(unavailable());
        }
        let clock = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .map_err(|_| unavailable())
        };
        let started = clock()?;
        let expected = read_delete_draft_credential(store, policy, headers, path, started)?;
        if read_delete_draft_credential(store, policy, headers, path, started)? != expected {
            return Err(unavailable());
        }
        let owner = AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| unavailable())?;
        same_writer_delete_draft_credential(&tx, policy, headers, path, clock()?, &expected)?;
        // Unlike MCP draft.delete, the legacy direct DELETE route checks
        // actual token restrictions and ownership, not the global send gate.
        let deleted =
            delete_draft_in_transaction(&tx, &owner, id).map_err(|error| match error {
                DraftDeleteStoreError::ImmutableReceipt => {
                    refusal(409, "approved drafts are immutable receipts")
                }
                DraftDeleteStoreError::Changed => refusal(409, "draft changed during deletion"),
                _ => unavailable(),
            })?;
        same_writer_delete_draft_credential(&tx, policy, headers, path, clock()?, &expected)?;
        tx.commit().map_err(|_| unavailable())?;
        let missing = |db: &Connection| {
            db.query_row("SELECT 1 FROM main.drafts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",rusqlite::params![owner.user_id(),id],|_|Ok(())).optional().map(|v|v.is_none()).map_err(|_|unavailable())
        };
        if !missing(writer)?
            || !missing(&store.connection)?
            || read_delete_draft_credential(store, policy, headers, path, clock()?)? != expected
        {
            return Err(unavailable());
        }
        Ok(NativeReadReply {
            status: 200,
            body: json!({"deleted":deleted}),
        })
    };
    run().unwrap_or_else(|r| r)
}
