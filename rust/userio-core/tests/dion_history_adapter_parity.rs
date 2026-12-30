//! Standalone synthetic tests for ordinary decoded DION history only.
//! No provider SDK, messages, credentials, encryption, or network.
#[path = "../src/dion_history_adapter.rs"]
mod dion_history_adapter;
use dion_history_adapter::*;

fn context() -> BoundHistory<'static> {
    BoundHistory { account_ref: "dion:fixture:account", conversation_id: "local-chat", peer_id: "fictional-room", own_provider_user: "own" }
}
fn request() -> HistoryRefresh<'static> {
    HistoryRefresh { version: 1, request_id: "fixture-request", operation: "history.refresh", account_ref: "dion:fixture:account", conversation_id: "local-chat", cursor: "", limit: 3 }
}
fn row(id: &str, at: f64, creator: &str, nested: &str, name: &str, email: &str) -> DecodedDionRow<String> {
    DecodedDionRow {
        provider_message_id: id.into(), peer_id: "fictional-room".into(), created_at: at, edited_at: 13.0,
        creator_id: creator.into(), nested_creator_id: nested.into(), creator_name: name.into(), creator_email: email.into(),
        decoded_body: "fictional decoded body".into(), decoded_attachments: vec!["fictional-media".into()], provider_reply_to: "reply-ref".into(),
    }
}
#[test]
fn exact_legacy_identity_fallbacks_and_sorting() {
    let rows = vec![row("b", 12.0, "", "own", "", "fixture@invalid"), row("a", 12.0, "peer", "own", "Named", ""), row("c", 11.0, "", "", "", "")];
    let page = normalize_page(&context(), &request(), rows).unwrap();
    assert_eq!(page.request_id, "fixture-request");
    assert_eq!(page.messages.iter().map(|m| m.provider_message_id.as_str()).collect::<Vec<_>>(), vec!["c","a","b"]);
    let incoming = &page.messages[1];
    assert_eq!(incoming.message_id,"dion:fixture:account|fictional-room:a");
    assert_eq!(incoming.sender,"peer"); assert_eq!(incoming.sender_name,"Named");
    assert_eq!(incoming.direction,Direction::Incoming);
    let outgoing=&page.messages[2];
    assert_eq!(outgoing.sender,"own"); assert_eq!(outgoing.sender_name,"fixture@invalid");
    assert_eq!(outgoing.direction,Direction::Outgoing);
    assert_eq!(outgoing.body,"fictional decoded body"); assert_eq!(outgoing.edited_at,13.0);
    assert_eq!(outgoing.attachments,vec!["fictional-media"]); assert_eq!(outgoing.provider_reply_to,"reply-ref");
    assert_eq!(page.messages[0].sender,"fictional-room"); assert!(page.messages[0].sender_name.is_empty());
    assert_eq!(page.next_cursor,""); assert!(page.partial); assert!(!page.more_stored); assert_eq!(page.page_limit,3);
}
#[test]
fn exact_unicode_limits_and_empty_attachment_fallback_flag() {
    let mut r=row("opaque_id-23",-1.0,"peer","","","");
    r.creator_name="Ж".repeat(161);r.decoded_body="😀".repeat(50_001);r.decoded_attachments.clear();r.edited_at=0.0;
    let page=normalize_page(&context(),&request(),vec![r]).unwrap();let m=&page.messages[0];
    assert_eq!(m.sender_name.chars().count(),160);assert_eq!(m.body.chars().count(),50_000);
    assert_eq!(m.received_at,-1.0);assert_eq!(m.edited_at,0.0);
    assert!(m.requires_existing_attachment_lookup());
}
#[test]
fn whole_page_refused_on_malformed_or_wrong_peer() {
    let mut wrong=row("valid",1.0,"peer","","","");wrong.peer_id="another-fictional-room".into();
    assert_eq!(normalize_page(&context(),&request(),vec![wrong]),Err(HistoryError::Unknown));
    for (id,at,body) in [("",1.0,"x"),("bad:id",1.0,"x"),("x",0.0,"x"),("x",f64::NAN,"x"),("x",1.0,"")] {
        let mut bad=row(id,at,"peer","","","");bad.decoded_body=body.into();
        assert_eq!(normalize_page(&context(),&request(),vec![row("valid",3.0,"peer","","",""),bad]),Err(HistoryError::Unknown));
    }
    let mut req=request();req.limit=1;
    assert_eq!(normalize_page(&context(),&req,vec![row("a",1.0,"peer","","",""),row("b",2.0,"peer","","","")]),Err(HistoryError::Unknown));
}
#[derive(Default)] struct FakePort { calls: usize, fail: bool }
impl DecodedHistoryPort<String> for FakePort {
    type Error=&'static str;
    fn first_page(&mut self,effect: FirstPageEffect<'_>)->Result<Vec<DecodedDionRow<String>>,Self::Error>{
        self.calls+=1;assert_eq!(effect.peer_id,"fictional-room");assert_eq!(effect.after,"");assert_eq!(effect.limit,3);
        if self.fail {Err("synthetic failure")} else {Ok(vec![row("a",1.0,"peer","","","")])}
    }
}
#[test]
fn typed_port_has_one_read_and_no_retry_or_admission() {
    let mut port=FakePort::default();let mut req=request();req.cursor="not-supported";
    assert_eq!(refresh_once(&context(),&req,&mut port),Err(RefreshError::Projection(HistoryError::UnsupportedOperation)));assert_eq!(port.calls,0);
    req=request();req.account_ref="other";
    assert_eq!(refresh_once(&context(),&req,&mut port),Err(RefreshError::Projection(HistoryError::InvalidRequest)));assert_eq!(port.calls,0);
    req=request();req.conversation_id="other";
    assert_eq!(refresh_once(&context(),&req,&mut port),Err(RefreshError::Projection(HistoryError::NotFound)));assert_eq!(port.calls,0);
    let page=refresh_once(&context(),&request(),&mut port).unwrap();assert_eq!(page.messages.len(),1);assert_eq!(port.calls,1);
    port.fail=true;
    assert_eq!(refresh_once(&context(),&request(),&mut port),Err(RefreshError::Transport("synthetic failure")));assert_eq!(port.calls,2);
}
