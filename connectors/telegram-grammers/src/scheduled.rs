use crate::{native::{hash, OwnershipGuard}, scheduled_receipts::Ledger, store::Config};
use grammers_tl_types::Serializable;
use grammers_tl_types::{enums as e, functions::messages as api, types as t};
use opentele2_grammers::client::Invoker;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
type Result<T> = std::result::Result<T, &'static str>;

fn date(v: &Value) -> Result<i32> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "invalid_request")?
        .as_secs();
    v.as_u64()
        .filter(|n| *n >= now + 60 && *n < now + 366 * 86400)
        .and_then(|n| i32::try_from(n).ok())
        .ok_or("invalid_request")
}

async fn history<I: Invoker>(i: &I, peer: e::InputPeer) -> Result<Vec<Value>> {
    let raw = i
        .invoke(&api::GetScheduledHistory { peer, hash: 0 })
        .await
        .map_err(|_| "unknown")?;
    Ok(crate::provider::unpack(raw).map_err(|_|"unknown")?.into_iter().filter_map(|m|{
        let e::Message::Message(m)=m else {return None};
        let media=match m.media {
            Some(e::MessageMedia::Photo(_))=>"photo",
            Some(e::MessageMedia::Document(d)) if d.video || matches!(d.document.as_ref(),Some(e::Document::Document(doc)) if doc.attributes.iter().any(|a|matches!(a,e::DocumentAttribute::Video(_))))=>"video",
            Some(e::MessageMedia::Document(_))=>"document",Some(_)=>"other",None=>""};
        let mut row=json!({"message_id":m.id,"text":m.message,"schedule_date":m.date,"group_id":m.grouped_id.map(|n|n.to_string()),"media":media,"edit_date":m.edit_date});
        row["version"]=json!(hash(row.to_string().as_bytes())); Some(row)
    }).collect())
}

async fn manage<I: Invoker>(i: &I, peer: e::InputPeer, v: &Value) -> Result<Value> {
    let rows = history(i, peer.clone()).await?;
    if v["op"] == "scheduled_list" {
        return Ok(json!({"messages":rows}));
    }
    let old = rows
        .iter()
        .find(|r| r["message_id"] == v["message_id"])
        .ok_or("not_found")?;
    if v["confirm"] != true || old["version"] != v["expected_version"] {
        return Err("invalid_request");
    }
    let id = old["message_id"].as_i64().unwrap() as i32;
    if v["op"] == "scheduled_cancel" {
        let request=api::DeleteScheduledMessages { peer: peer.clone(), id: vec![id] };
        let mut result=i.invoke(&request).await;
        let mut rows=history(i, peer.clone()).await?;
        if matches!(&result,Err(grammers_mtsender::InvocationError::Dropped(_)))
            && unchanged(&rows,old) && old["schedule_date"].as_i64().is_some_and(|when|when>unix_now().unwrap_or(i64::MAX)) {
            result=i.invoke(&request).await;
            rows=history(i, peer).await?;
        }
        return cancel_readback(&rows, id, result.is_ok(), old["schedule_date"].as_i64(), unix_now()?);
    }
    let when = date(v.get("schedule_date").unwrap_or(&old["schedule_date"]))?;
    if !old["group_id"].is_null() && old["schedule_date"] != when {
        return Err("invalid_request");
    }
    let text = v
        .get("text")
        .unwrap_or(&old["text"])
        .as_str()
        .ok_or("invalid_request")?;
    if old["text"] == text && old["schedule_date"] == when {
        return Ok(json!({"message":old}));
    }
    // A dropped response does not prove the edit failed. The exact original
    // scheduled ID and desired fields are the authoritative readback.
    let request=api::EditMessage {
        peer: peer.clone(),
        id,
        message: (old["text"] != text).then(|| text.to_owned()),
        schedule_date: Some(when),
        no_webpage: false,
        invert_media: false,
        media: None,
        reply_markup: None,
        entities: None,
        schedule_repeat_period: None,
        quick_reply_shortcut_id: None,
        rich_message: None,
    };
    let result=i.invoke(&request).await;
    let mut rows=history(i, peer.clone()).await?;
    if matches!(&result,Err(grammers_mtsender::InvocationError::Dropped(_))) && unchanged(&rows,old) {
        let _result=i.invoke(&request).await;
        rows=history(i, peer).await?;
    }
    edit_readback(rows, id, text, when)
}

fn unchanged(rows: &[Value], old: &Value) -> bool {
    rows.iter().any(|r|r["message_id"]==old["message_id"] && r["version"]==old["version"])
}

fn unix_now() -> Result<i64> {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .ok().and_then(|d|i64::try_from(d.as_secs()).ok()).ok_or("unknown")
}

fn edit_readback(rows: Vec<Value>, id: i32, text: &str, when: i32) -> Result<Value> {
    let row=rows.into_iter().find(|r|r["message_id"]==id && r["text"]==text
                                  && r["schedule_date"]==when).ok_or("unknown")?;
    Ok(json!({"message":row}))
}

fn cancel_readback(rows: &[Value], id: i32, acknowledged: bool, scheduled: Option<i64>, now: i64) -> Result<Value> {
    if rows.iter().any(|r|r["message_id"]==id) {
        return Err("unknown");
    }
    // Without the deletion acknowledgement, absence after the scheduled
    // publish time is ambiguous: it may have been sent, not cancelled.
    if !acknowledged && !scheduled.is_some_and(|when|when>now) {
        return Err("unknown");
    }
    Ok(json!({"cancelled":true,"message_id":id}))
}

#[cfg(test)]
mod reconciliation_tests {
    use super::*;

    #[test]
    fn lost_edit_ack_uses_exact_id_and_fields() {
        let row=json!({"message_id":77,"text":"edited","schedule_date":2000});
        assert_eq!(edit_readback(vec![row.clone()],77,"edited",2000).unwrap(),
                   json!({"message":row}));
        assert!(edit_readback(vec![json!({"message_id":78,"text":"edited","schedule_date":2000})],77,"edited",2000).is_err());
        assert!(edit_readback(vec![json!({"message_id":77,"text":"old","schedule_date":2000})],77,"edited",2000).is_err());
    }

    #[test]
    fn retry_requires_same_original_scheduled_version() {
        let old=json!({"message_id":77,"version":"original"});
        assert!(unchanged(&[old.clone()],&old));
        assert!(!unchanged(&[json!({"message_id":77,"version":"new"})],&old));
        assert!(!unchanged(&[json!({"message_id":78,"version":"original"})],&old));
        assert!(!unchanged(&[],&old));
    }

    #[test]
    fn scheduled_queue_readback_requires_all_exact_correlated_ids() {
        let rows=vec![json!({"message_id":77,"text":"first","schedule_date":2000}),
                      json!({"message_id":78,"text":"","schedule_date":2000})];
        assert!(verify_schedule(&rows,&[77,78],"first",2000));
        assert!(!verify_schedule(&rows,&[77,79],"first",2000));
        assert!(!verify_schedule(&rows,&[78,77],"first",2000));
        assert!(!verify_schedule(&rows,&[77,78],"first",2001));
    }

    #[test]
    fn lost_cancel_ack_needs_absent_future_id() {
        assert_eq!(cancel_readback(&[],77,false,Some(2000),1000).unwrap(),json!({"cancelled":true,"message_id":77}));
        assert!(cancel_readback(&[json!({"message_id":77})],77,false,Some(2000),1000).is_err());
        assert!(cancel_readback(&[],77,false,Some(1000),1000).is_err());
        assert!(cancel_readback(&[],77,false,None,1000).is_err());
        assert!(cancel_readback(&[],77,true,Some(1000),1000).is_ok());
    }
}

struct File {
    name: String,
    mime: String,
    data: Vec<u8>,
}
fn files(c: &Config, v: &Value) -> Result<Vec<File>> {
    let db = Connection::open_with_flags(&c.db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "unavailable")?;
    let (draft, generation) = v["request_id"]
        .as_str()
        .and_then(|s| s.rsplit_once(':'))
        .ok_or("invalid_request")?;
    let (when,ids):(Option<i32>,String)=db.query_row("SELECT d.schedule_date,d.media_ids FROM drafts d JOIN conversations c ON c.id=d.conversation_id AND c.user_id=d.user_id WHERE d.user_id=? AND d.id=? AND d.delivery_attempt_generation=? AND d.conversation_id=? AND d.body=? AND c.account_ref=? AND d.status='sending' AND d.delivery_state='claimed'",params![c.user,draft,generation,v["conversation_id"].as_str(),v["text"].as_str(),c.account],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|"forbidden")?;
    let ids: Vec<String> = serde_json::from_str(&ids).map_err(|_| "forbidden")?;
    if json!(when) != v["schedule_date"]
        || when.is_some() != (v["op"] == "schedule")
        || ids.len() > 10
        || (ids.is_empty() && when.is_none())
        || json!(ids) != v["attachments"]
    {
        return Err("forbidden");
    }
    ids.iter().map(|uid|{
        let (meta,data):(String,Vec<u8>)=db.query_row("SELECT metadata,data FROM messenger_uploads WHERE user_id=? AND id=? AND action_id=? AND expires_at>unixepoch()",params![c.user,uid,draft],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|"invalid_request")?;
        let m:Value=serde_json::from_str(&meta).map_err(|_|"invalid_request")?;
        if m["sha256"]!=hash(&data){return Err("invalid_request")}
        Ok(File{name:m["filename"].as_str().ok_or("invalid_request")?.into(),mime:m["mime_type"].as_str().ok_or("invalid_request")?.into(),data})
    }).collect()
}

async fn upload(client: &grammers_client::Client, f: File) -> Result<e::InputMedia> {
    let file = client
        .upload_stream(&mut f.data.as_slice(), f.data.len(), f.name.clone())
        .await
        .map_err(|_| "invalid_request")?
        .raw;
    if matches!(f.mime.as_str(), "image/jpeg" | "image/png" | "image/webp") {
        return Ok(t::InputMediaUploadedPhoto {
            file,
            spoiler: false,
            live_photo: false,
            stickers: None,
            ttl_seconds: None,
            video: None,
        }
        .into());
    }
    let mut attributes = vec![t::DocumentAttributeFilename { file_name: f.name }.into()];
    if f.mime == "video/mp4" {
        attributes.push(
            t::DocumentAttributeVideo {
                round_message: false,
                supports_streaming: true,
                nosound: false,
                duration: 0.,
                w: 0,
                h: 0,
                preload_prefix_size: None,
                video_start_ts: None,
                video_codec: None,
            }
            .into(),
        )
    }
    Ok(t::InputMediaUploadedDocument {
        file,
        attributes,
        nosound_video: f.mime == "video/mp4",
        mime_type: f.mime,
        force_file: false,
        spoiler: false,
        thumb: None,
        stickers: None,
        video_cover: None,
        video_timestamp: None,
        ttl_seconds: None,
    }
    .into())
}

pub(crate) async fn execute<I: Invoker>(
    i: &I,
    client: Option<&grammers_client::Client>,
    peer: e::InputPeer,
    c: &Config,
    owner: &OwnershipGuard,
    v: Value,
) -> Result<Value> {
    if v["op"].as_str().unwrap_or("").starts_with("scheduled_") {
        return manage(i, peer, &v).await;
    }
    let files = files(c, &v)?;
    let count = files.len().max(1);
    let message = v["text"].as_str().ok_or("invalid_request")?.to_string();
    let key = hash(format!("post:{}:{}:{}", c.user, c.account, v["request_id"]).as_bytes());
    let random_id = i64::from_str_radix(&key[..15], 16).unwrap();
    let schedule_date = v.get("schedule_date").map(date).transpose()?;
    let peer_ref=v["peer_ref"].as_str().ok_or("invalid_request")?;
    let randoms=(0..count).map(|idx|random_id+idx as i64).collect::<Vec<_>>();
    let binding=hash(format!("schedule:{}:{}:{}",c.user,c.account,v).as_bytes());
    let mut multi_media = vec![];
    for (idx, file) in files.into_iter().enumerate() {
        let mut media = upload(client.ok_or("unavailable")?, file).await?;
        if count > 1 {
            let uploaded = i
                .invoke(&api::UploadMedia {
                    peer: peer.clone(),
                    media,
                    business_connection_id: None,
                })
                .await
                .map_err(|_| "invalid_request")?;
            media = grammers_client::media::Media::from_raw(uploaded)
                .and_then(|m| m.to_raw_input_media())
                .ok_or("invalid_request")?;
        }
        multi_media.push(t::InputSingleMedia {
            media,
            random_id: random_id + idx as i64,
            message: if idx == 0 {
                message.clone()
            } else {
                String::new()
            },
            entities: None,
        });
    }
    if let Some(when)=schedule_date {
        let fresh={
            let mut ledger=Ledger::open(owner,&c.account,true)?.ok_or("unknown")?;
            ledger.reserve(&binding,peer_ref,&randoms)?
        };
        if !fresh {
            let ids=recover_schedule(i,peer.clone(),owner,&c.account,&binding,peer_ref,&randoms,&message,when).await?;
            return Ok(schedule_result(&ids,peer_ref,"scheduled"));
        }
    }
    let updates = match multi_media.len() {
        0 => {
            i.invoke(&api::SendMessage {
                no_webpage: true,
                silent: false,
                background: false,
                clear_draft: false,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: false,
                allow_paid_floodskip: false,
                peer: peer.clone(),
                reply_to: None,
                message: message.clone(),
                random_id,
                reply_markup: None,
                entities: None,
                schedule_date,
                schedule_repeat_period: None,
                send_as: None,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_stars: None,
                suggested_post: None,
                rich_message: None,
            })
            .await
        }
        1 => {
            i.invoke(&api::SendMedia {
                silent: false,
                background: false,
                clear_draft: false,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: false,
                allow_paid_floodskip: false,
                peer: peer.clone(),
                reply_to: None,
                media: multi_media.pop().unwrap().media,
                message: message.clone(),
                random_id,
                reply_markup: None,
                entities: None,
                schedule_date,
                schedule_repeat_period: None,
                send_as: None,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_stars: None,
                suggested_post: None,
            })
            .await
        }
        _ => {
            i.invoke(&api::SendMultiMedia {
                silent: false,
                background: false,
                clear_draft: false,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: false,
                allow_paid_floodskip: false,
                peer: peer.clone(),
                reply_to: None,
                multi_media: multi_media.into_iter().map(Into::into).collect(),
                schedule_date,
                send_as: None,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_stars: None,
            })
            .await
        }
    };
    let updates=match updates {
        Ok(value)=>value,
        Err(error)=>{
            let reason=match &error {
        grammers_mtsender::InvocationError::Rpc(rpc) if matches!(rpc.name.as_str(),"MEDIA_INVALID"|"MEDIA_GROUPED_INVALID"|"PHOTO_INVALID_DIMENSIONS"|"PHOTO_EXT_INVALID"|"SCHEDULE_DATE_TOO_LATE"|"SCHEDULE_TOO_MUCH"|"CHAT_WRITE_FORBIDDEN"|"CHAT_ADMIN_REQUIRED"|"CHAT_SEND_MEDIA_FORBIDDEN"|"MESSAGE_TOO_LONG"|"MEDIA_CAPTION_TOO_LONG") => {
            eprintln!("Telegram rejected post: {}",rpc.name);
            "invalid_request"
        }
        _=>"unknown"
            };
            if reason=="unknown" {
                if let Some(when)=schedule_date {
                    let ids=recover_schedule(i,peer.clone(),owner,&c.account,&binding,peer_ref,&randoms,&message,when).await?;
                    return Ok(schedule_result(&ids,peer_ref,"scheduled"));
                }
            }
            return Err(reason);
        }
    };
    let response_hash=hash(&updates.to_bytes());
    let mut ids = vec![0; count];
    let mut scheduled_ids = Vec::new();
    let list = match updates {
        e::Updates::Updates(x) => x.updates,
        e::Updates::Combined(x) => x.updates,
        e::Updates::UpdateShortSentMessage(x) if count == 1 => {
            ids[0] = x.id;
            vec![]
        }
        _ if schedule_date.is_some()=>vec![],
        _ => return Err("unknown"),
    };
    for u in list {
        if let e::Update::NewScheduledMessage(ref update)=u {
            if let e::Message::Message(ref m)=update.message {
                if Some(m.date)==schedule_date {scheduled_ids.push(m.id)}
            }
        }
        if let e::Update::MessageId(m) = u {
            if let Some(slot) = ids.get_mut(m.random_id.wrapping_sub(random_id) as usize) {
                *slot = m.id
            }
        }
    }
    let mut used_unkeyed=false;
    if schedule_date.is_some() && scheduled_ids.len()==count && ids.iter().all(|id|*id==0) {
        ids=scheduled_ids;
        used_unkeyed=true;
    }
    if let Some(when) = schedule_date {
        // A direct response and its exact IDs are persisted before history.
        // For albums, never infer a random-ID mapping from unkeyed scheduled
        // update order: the catch-up stream can supply the exact mappings.
        let keyed=count==1 || !used_unkeyed;
        if keyed {
            let ledger=Ledger::open(owner,&c.account,false)?.ok_or("unknown")?;
            for (&random,&id) in randoms.iter().zip(&ids) {ledger.map(random,id,&response_hash)?;}
        }
        if used_unkeyed && count>1 {
            // The successful original RPC's own scheduled update vector is
            // still sufficient for the existing response contract after exact
            // queue readback. It is not an independent random-ID mapping.
            if verify_schedule(&history(i,peer.clone()).await?,&ids,&message,when) {
                return Ok(schedule_result(&ids,peer_ref,"scheduled"));
            }
        }
        let ids=recover_schedule(i,peer,owner,&c.account,&binding,peer_ref,&randoms,&message,when).await?;
        return Ok(schedule_result(&ids,peer_ref,"scheduled"));
    }
    if ids.iter().any(|id| *id<=0) {return Err("unknown")}
    Ok(schedule_result(&ids,peer_ref,"sent"))
}

fn schedule_result(ids:&[i32],peer:&str,status:&str)->Value {
    json!({"message_ref":ids.iter().map(ToString::to_string).collect::<Vec<_>>().join(","),
           "peer_ref":peer,"status":status})
}

fn verify_schedule(rows:&[Value],ids:&[i32],message:&str,when:i32)->bool {
    !ids.is_empty() && ids.iter().enumerate().all(|(n,id)|rows.iter().any(|row|
        row["message_id"]==*id && row["schedule_date"]==when
        && row["text"]==(if n==0 {message} else {""})))
}

async fn recover_schedule<I:Invoker>(
    i:&I, peer:e::InputPeer, owner:&OwnershipGuard, account:&str,
    binding:&str, peer_ref:&str, randoms:&[i64], text:&str, when:i32,
)->Result<Vec<i32>> {
    for attempt in 0..6 {
        let ids={
            let ledger=Ledger::open(owner,account,false)?.ok_or("unknown")?;
            ledger.ids(binding,peer_ref,randoms)?
        };
        if let Some(ids)=ids {
            if let Ok(rows)=history(i,peer.clone()).await {
                if verify_schedule(&rows,&ids,text,when) {
                    let mut ledger=Ledger::open(owner,account,false)?.ok_or("unknown")?;
                    ledger.mark_verified(binding,peer_ref,randoms,&ids)?;
                    return Ok(ids)
                }
            }
        }
        if attempt!=5 {tokio::time::sleep(std::time::Duration::from_millis(250)).await;}
    }
    Err("unknown") // no claim of absence or another send
}
