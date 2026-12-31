//! Unactivated DION v1 history.refresh composition for an already admitted
//! and bound conversation. Reuses the ordinary canonical source/author and
//! live-result validators. This module owns no account, client, credential,
//! provider decoding, network, read acknowledgement, or persistence.
use crate::dion_history_adapter::{self, BoundHistory, DecodedHistoryPort, Direction, HistoryError, HistoryMessage, HistoryRefresh, RefreshError};
use crate::source_projection::{canonical_author, canonical_source, Author, Routing, Source};
use serde_json::{json, Map, Value};

#[derive(Clone, Copy, Debug)]
pub(crate) struct AdmittedDionProjection<'a> {
    pub(crate) history: BoundHistory<'a>,
    // Existing conversation record, selected by the caller; never inferred from provider content.
    pub(crate) conversation_kind: &'a str,
}

/// The ordinary Messenger projection reads stored media only if the decoded
/// attachment vector is empty. The caller implements this read on already
/// authorized store data; this module does not open a store or pull media.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StoredMediaRead<'a> {
    pub(crate) account_ref: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) peer_id: &'a str,
    pub(crate) message_id: &'a str,
}
pub(crate) trait StoredMediaPort {
    type Error;
    fn read_media(&mut self, scope: StoredMediaRead<'_>) -> Result<Vec<Value>, Self::Error>;
}

fn parse_request(request: &Value) -> Result<HistoryRefresh<'_>,HistoryError> {
    let input=request.get("input").and_then(Value::as_object).ok_or(HistoryError::InvalidRequest)?;
    if input.len()!=3 || !["conversation_id","limit","cursor"].iter().all(|key|input.contains_key(*key)) {
        return Err(HistoryError::InvalidRequest);
    }
    let string=|key|request.get(key).and_then(Value::as_str).ok_or(HistoryError::InvalidRequest);
    let version=request.get("version").and_then(Value::as_u64).and_then(|n|u32::try_from(n).ok()).ok_or(HistoryError::InvalidRequest)?;
    let limit=input["limit"].as_u64().and_then(|n|u16::try_from(n).ok()).ok_or(HistoryError::InvalidRequest)?;
    Ok(HistoryRefresh {
        version,request_id:string("request_id")?,operation:string("operation")?,account_ref:string("account_ref")?,
        conversation_id:input["conversation_id"].as_str().ok_or(HistoryError::InvalidRequest)?,
        cursor:input["cursor"].as_str().ok_or(HistoryError::InvalidRequest)?,limit,
    })
}

fn media_fields(message_id: &str, rows: Vec<Value>) -> Result<Vec<Value>, HistoryError> {
    rows.into_iter().enumerate().map(|(index,row)| {
        let input=row.as_object().ok_or(HistoryError::Unknown)?;
        // Ordinary DION decoded media has no Telegram routing record. That
        // special legacy routing path remains with the existing projection.
        if input.get("kind").and_then(Value::as_str)==Some("telegram_routing") {return Err(HistoryError::Unknown);}
        let mut output=Map::new();
        for key in ["kind","filename","content_type","size","idx"] {
            if let Some(value)=input.get(key){output.insert(key.to_owned(),value.clone());}
        }
        let attachment_id=match input.get("attachment_id") {
            None|Some(Value::Null)|Some(Value::Bool(false))=>String::new(),
            Some(Value::String(value))=>value.clone(),
            Some(Value::Bool(true))=>"True".to_owned(),
            Some(Value::Number(value)) if value.as_i64().is_some()||value.as_u64().is_some()=>{
                if value.as_f64()==Some(0.0){String::new()}else{value.to_string()}
            }
            // Nonordinary legacy coercions are not silently reinterpreted.
            _=>return Err(HistoryError::Unknown),
        };
        output.insert("message_id".into(),json!(message_id));
        output.insert("attachment_index".into(),json!(index));
        output.insert("attachment_id".into(),json!(attachment_id));
        Ok(Value::Object(output))
    }).collect()
}

fn project_message<M:StoredMediaPort>(admitted: &AdmittedDionProjection<'_>, message: HistoryMessage<Value>, stored: &mut M) -> Result<Value, HistoryError> {
    let b=&admitted.history;
    let direction=match message.direction {Direction::Incoming=>"incoming",Direction::Outgoing=>"outgoing"};
    let routing=Routing::default();
    let author=canonical_author(Author{
        channel:"dion", account_ref:b.account_ref, conversation_kind:admitted.conversation_kind, peer_id:b.peer_id,
        direction,sender:&message.sender,sender_name:&message.sender_name,gmail_sender_id:"",
    },routing);
    let source=canonical_source(Source{
        account_ref:b.account_ref,conversation_id:b.conversation_id,peer_id:b.peer_id,conversation_kind:admitted.conversation_kind,
        channel:"dion",message_id:&message.message_id,provider_message_id:&message.provider_message_id,direction,
        thread_id:"",reply_to:&message.provider_reply_to,
    },routing);
    let attachments=if message.requires_existing_attachment_lookup(){
        stored.read_media(StoredMediaRead{
            account_ref:b.account_ref,conversation_id:b.conversation_id,peer_id:b.peer_id,message_id:&message.message_id,
        }).map_err(|_|HistoryError::Unknown)?
    }else{message.attachments};
    let media=media_fields(&message.message_id,attachments)?;
    Ok(json!({"source":source,"author":author,"text":message.body,"at":message.received_at,"edited_at":message.edited_at,"media":media}))
}

fn result<P:DecodedHistoryPort<Value>,M:StoredMediaPort>(admitted: &AdmittedDionProjection<'_>, request: &Value, port: &mut P, stored: &mut M) -> Result<Value,HistoryError> {
    let request=parse_request(request)?;
    let page=dion_history_adapter::refresh_once(&admitted.history,&request,port).map_err(|error|match error {
        RefreshError::Projection(error)=>error,RefreshError::Transport(_)=>HistoryError::Unknown,
    })?;
    // Use the ordinary live-history identity check before any optional media read.
    let ids=json!(page.messages.iter().map(|m|[&m.message_id,&m.provider_message_id]).collect::<Vec<_>>());
    if !crate::read_contract::unique_live_history_ids(&ids) {return Err(HistoryError::Unknown);}
    let messages=page.messages.into_iter().map(|message|project_message(admitted,message,stored)).collect::<Result<Vec<_>,_>>()?;
    let result=json!({"messages":messages,"next_cursor":page.next_cursor,"partial":page.partial,
        "more_stored":page.more_stored,"page_limit":page.page_limit});
    // The existing provider-mode header rule is the source of truth.
    let checked=crate::live_history_header::evaluate(&json!({"mode":"provider","limit":request.limit,"page":result})).map_err(|_|HistoryError::Unknown)?;
    if checked["valid"]!=true {return Err(HistoryError::Unknown);}
    Ok(result)
}

/// Match the ordinary connector envelope and error shape; do not attach an
/// effect receipt or grant freshness. Registry error classification remains
/// unchanged. This intentionally does not register a capability/route.
pub(crate) fn execute_admitted<P:DecodedHistoryPort<Value>,M:StoredMediaPort>(admitted: &AdmittedDionProjection<'_>, request: &Value, port: &mut P, stored: &mut M) -> Value {
    let request_id=request.get("request_id").cloned().unwrap_or(Value::Null);
    match result(admitted,request,port,stored){
        Ok(value)=>json!({"version":1,"request_id":request_id,"ok":true,"result":value}),
        Err(error)=>json!({"version":1,"request_id":request_id,"ok":false,"error":{"code":error.code()}}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dion_history_adapter::{DecodedDionRow,FirstPageEffect};
    fn admitted()->AdmittedDionProjection<'static>{AdmittedDionProjection{history:BoundHistory{
        account_ref:"dion:fixture:account",conversation_id:"local-chat",peer_id:"fictional-room",own_provider_user:"own"},conversation_kind:"group"}}
    fn request()->Value{json!({"version":1,"request_id":"fictional-request","operation":"history.refresh","account_ref":"dion:fixture:account","input":{"conversation_id":"local-chat","limit":3,"cursor":""}})}
    fn row(id:&str,sender:&str,media:Vec<Value>)->DecodedDionRow<Value>{DecodedDionRow{
        provider_message_id:id.into(),peer_id:"fictional-room".into(),created_at:12.0,edited_at:13.0,
        creator_id:sender.into(),nested_creator_id:"".into(),creator_name:"Fixture".into(),creator_email:"".into(),
        decoded_body:"Fictional decoded text".into(),decoded_attachments:media,provider_reply_to:"reply-ref".into()}}
    #[derive(Default)]struct ReadPort{calls:usize,fail:bool,rows:Vec<DecodedDionRow<Value>>}
    impl DecodedHistoryPort<Value> for ReadPort{type Error=();fn first_page(&mut self,effect:FirstPageEffect<'_>)->Result<Vec<DecodedDionRow<Value>>,()>{
        self.calls+=1;assert_eq!(effect.peer_id,"fictional-room");assert_eq!(effect.after,"");assert_eq!(effect.limit,3);
        if self.fail{Err(())}else{Ok(std::mem::take(&mut self.rows))}}}
    #[derive(Default)]struct MediaPort{calls:Vec<String>,fail:bool}
    impl StoredMediaPort for MediaPort{type Error=();fn read_media(&mut self,scope:StoredMediaRead<'_>)->Result<Vec<Value>,()>{
        assert_eq!(scope.account_ref,"dion:fixture:account");assert_eq!(scope.conversation_id,"local-chat");assert_eq!(scope.peer_id,"fictional-room");
        self.calls.push(scope.message_id.to_owned());if self.fail{Err(())}else{Ok(vec![json!({"kind":"file","attachment_id":"stored-fixture","filename":"stored.txt","provider_ref":"never returned"})])}}}
    #[test]
    fn exact_common_envelope_projection_and_one_bound_media_lookup(){
        let mut read=ReadPort{rows:vec![row("b","own",vec![json!({"kind":"image","filename":"photo.png","size":3,"provider_ref":"not returned"})]),row("a","peer",vec![])],..Default::default()};
        let mut media=MediaPort::default();let response=execute_admitted(&admitted(),&request(),&mut read,&mut media);
        assert_eq!(read.calls,1);assert_eq!(media.calls,vec!["dion:fixture:account|fictional-room:a"]);
        assert_eq!(response["version"],1);assert_eq!(response["request_id"],"fictional-request");assert_eq!(response["ok"],true);
        let result=&response["result"];assert_eq!(result["partial"],true);assert_eq!(result["page_limit"],3);assert_eq!(result["next_cursor"],"");assert_eq!(result["more_stored"],false);
        let a=&result["messages"][0];let b=&result["messages"][1];
        assert_eq!(a["source"]["provider_message_id"],"a");assert_eq!(a["source"]["reply_to_provider_message_id"],"reply-ref");assert_eq!(a["source"]["invocation"],json!({"mention":false,"reply":false}));
        assert_eq!(a["author"]["id"],"peer");assert_eq!(a["author"]["role"],"interlocutor");assert_eq!(b["author"]["id"],"account");assert_eq!(b["author"]["role"],"owner");
        assert_eq!(a["media"][0]["attachment_id"],"stored-fixture");assert_eq!(b["media"][0],json!({"kind":"image","filename":"photo.png","size":3,"message_id":"dion:fixture:account|fictional-room:b","attachment_index":0,"attachment_id":""}));
        assert!(a["media"][0].get("provider_ref").is_none());assert_eq!(b["text"],"Fictional decoded text");
    }
    #[test]
    fn exact_error_envelopes_do_not_retry_or_project_wrong_scope(){
        let mut read=ReadPort::default();let mut media=MediaPort::default();let mut bad=request();bad["input"]["cursor"]=json!("other");
        assert_eq!(execute_admitted(&admitted(),&bad,&mut read,&mut media),json!({"version":1,"request_id":"fictional-request","ok":false,"error":{"code":"unsupported_operation"}}));
        assert_eq!(read.calls,0);bad=request();bad["input"]["limit"]=json!(true);assert_eq!(execute_admitted(&admitted(),&bad,&mut read,&mut media)["error"]["code"],"invalid_request");assert_eq!(read.calls,0);
        read.fail=true;assert_eq!(execute_admitted(&admitted(),&request(),&mut read,&mut media)["error"]["code"],"unknown");assert_eq!(read.calls,1);assert!(media.calls.is_empty());
        assert_eq!(crate::read_contract::normalize_read_error(&json!("unknown"),&Value::Null),("unknown","unknown"));
    }
    #[test]
    fn malformed_identity_or_media_refuses_whole_result(){
        let mut read=ReadPort{rows:vec![row("x","peer",vec![]),row("x","peer",vec![])],..Default::default()};let mut media=MediaPort::default();
        assert_eq!(execute_admitted(&admitted(),&request(),&mut read,&mut media)["error"]["code"],"unknown");assert!(media.calls.is_empty());
        read.rows=vec![row("valid","peer",vec![])];media.fail=true;
        let response=execute_admitted(&admitted(),&request(),&mut read,&mut media);assert_eq!(response["error"]["code"],"unknown");assert!(response.get("result").is_none());assert_eq!(read.calls,2);assert_eq!(media.calls.len(),1);
    }
}
