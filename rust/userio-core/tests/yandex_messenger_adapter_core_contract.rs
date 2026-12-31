//! Standalone focused projection contract, no Cargo dependencies/transport.
#[path = "../src/yandex_messenger_adapter_core.rs"]
mod yandex;
use yandex::*;

const ACCOUNT: &str = "fixture-account";
const SELF: &str = "fixture-own";
const OTHER: &str = "fixture-other";
const STAMP: i64 = 1_700_000_000_000_000;

fn native<'a>(author: &'a str, text: Text<'a>) -> NativeMessage<'a> {
    NativeMessage { timestamp: Some(STAMP), last_edit_timestamp: None, author_guid: Some(author),
        author_display: Some("Synthetic author"), author_is_robot: false, text, attachments: Attachments::default() }
}
fn chat<'a>(peer: &'a str, messages: &'a [NativeMessage<'a>]) -> Chat<'a> {
    Chat { peer, partner_present: false, partner_display: None, chat_name: Some("Synthetic group"), messages }
}

#[test]
fn sender_is_not_peer_and_timestamp_identity_is_exact() {
    let mut second = native("second-author", Text::Direct("two")); second.timestamp = Some(STAMP+1);
    let records = [native(OTHER, Text::Nested(Some("one"))), second];
    let actual = project(&chat("group-test", &records), ACCOUNT, SELF, true).unwrap();
    assert_eq!(actual.len(), 2);
    assert_eq!(actual[0].source, "yandex");
    assert_eq!(actual[0].message_id, format!("{ACCOUNT}|group-test:{STAMP}"));
    assert_eq!(actual[1].message_id, format!("{ACCOUNT}|group-test:{}", STAMP+1));
    assert_ne!(actual[0].sender, actual[1].sender);
    assert!(actual.iter().all(|m| m.peer_id=="group-test" && m.conversation_kind==ConversationKind::Group
        && m.conversation_title=="Synthetic group" && m.direction==Direction::Incoming
        && m.sender_name=="Synthetic author" && m.reconciliation));
    assert_eq!(actual[0].received_at, 1_700_000_000.0);
    assert_eq!(actual[1].body, "two");
}

#[test]
fn private_partner_and_shape_fallback_then_channel() {
    let records = [native(SELF, Text::Direct("sent"))];
    let mut explicit = chat("opaque-peer", &records);
    explicit.partner_present = true; explicit.partner_display=Some("Synthetic partner");
    let actual = project(&explicit, ACCOUNT, SELF, false).unwrap();
    assert_eq!(actual[0].conversation_kind, ConversationKind::Direct);
    assert_eq!(actual[0].conversation_title, "Synthetic partner");
    assert_eq!(actual[0].direction, Direction::Outgoing);
    assert!(!actual[0].reconciliation);
    let shaped = "11111111-1111-1111-1111-111111111111_22222222-2222-2222-2222-222222222222";
    let actual = project(&chat(shaped, &records), ACCOUNT, SELF, true).unwrap();
    assert_eq!(actual[0].conversation_kind, ConversationKind::Direct);
    assert_eq!(actual[0].conversation_title, "");
    assert_eq!(project(&chat("1/opaque", &records), ACCOUNT, SELF, true).unwrap()[0].conversation_kind,
        ConversationKind::Channel);
    let non_ascii = "11111111-1111-1111-1111-111111111111_22222222-2222-2222-2222-22222222222А";
    assert_eq!(project(&chat(non_ascii, &records), ACCOUNT, SELF, true).unwrap()[0].conversation_kind, ConversationKind::Group);
}

#[test]
fn attachment_only_and_order_and_control_frames() {
    let control = native(OTHER, Text::Absent);
    let mut media = native(OTHER, Text::Nested(None));
    media.attachments = Attachments { voice: Some("{}"), image: Some("{\"opaque\": \"fixture\"}"),
        misc_file: Some("{\"file\": 1}") };
    media.timestamp = Some(STAMP+1);
    let mut invalid = native(OTHER, Text::Direct("skip"));
    invalid.timestamp = Some(0);
    let mut missing = native("", Text::Direct("skip"));
    missing.author_guid=None;
    let records=[control,media,invalid,missing,native(OTHER,Text::Nested(Some("")))];
    let actual = project(&chat("g", &records), ACCOUNT, SELF, true).unwrap();
    assert_eq!(actual.len(), 1);
    assert_eq!(actual[0].body, "");
    assert_eq!(actual[0].attachments, [
        Attachment { kind:AttachmentKind::Image, provider_ref:"{\"opaque\": \"fixture\"}", idx:0 },
        Attachment { kind:AttachmentKind::File, provider_ref:"{\"file\": 1}", idx:1 },
        Attachment { kind:AttachmentKind::Voice, provider_ref:"{}", idx:2 },
    ]);
}

#[test]
fn unicode_truncation_sender_fallback_bot_and_edit_timestamp() {
    let title="я".repeat(210); let display="я".repeat(205);
    let mut first=native(SELF,Text::Direct("a"));
    first.author_display=Some(&display); first.author_is_robot=true;
    first.last_edit_timestamp=Some((STAMP+2_000_000) as f64);
    let mut second=native(OTHER,Text::Direct("b"));
    second.author_display=Some(""); second.timestamp=Some(STAMP+1);
    let records=[first,second];
    let mut c=chat("g",&records);c.chat_name=Some(&title);
    let actual=project(&c,ACCOUNT,SELF,true).unwrap();
    assert_eq!(actual[0].sender_name.chars().count(),200);
    assert_eq!(actual[0].conversation_title.chars().count(),200);
    assert_eq!(actual[0].edited_at,1_700_000_002.0);
    assert!(actual[0].sender_is_bot);
    assert_eq!(actual[1].sender_name,OTHER);
    assert_eq!(actual[1].edited_at,0.0);
}

#[test]
fn ordinary_history_request_omits_empty_id_and_zero_before_and_keeps_bounds() {
    assert_eq!(history_request("",0,20),Ok(HistoryRequest { chat_id:None,max_timestamp:None,limit:20 }));
    assert_eq!(history_request("g",STAMP,50),Ok(HistoryRequest {chat_id:Some("g"),max_timestamp:Some(STAMP),limit:50}));
    assert_eq!(history_request("g",-1,20),Err(HistoryError::InvalidBounds));
    assert_eq!(history_request("g",0,0),Err(HistoryError::InvalidBounds));
    assert_eq!(history_request("g",0,51),Err(HistoryError::InvalidBounds));
    assert_eq!(history_request(&"я".repeat(201),0,20),Err(HistoryError::InvalidPeer));
    assert!(history_request(&"я".repeat(200),0,20).is_ok());
}

#[test]
fn initial_cursor_counts_raw_timestamp_even_if_not_projectable() {
    let mut system=native("",Text::Absent);system.timestamp=Some(5);
    let mut invalid=native(OTHER,Text::Direct("x"));invalid.timestamp=None;
    assert_eq!(initial_cursor(&[system,invalid,native(OTHER,Text::Direct("x"))]),Cursor::Before(5));
    assert_eq!(initial_cursor(&[invalid]),Cursor::Done);
}

#[test]
fn fair_backfill_only_one_live_cursor_and_bounds() {
    let pending=[PendingChat {peer:"skip",cursor:Cursor::Uninitialized},
        PendingChat {peer:"a",cursor:Cursor::Before(30)},
        PendingChat {peer:"done",cursor:Cursor::Done},
        PendingChat {peer:"b",cursor:Cursor::Before(90)}];
    for (turn,id,before) in [(0,"a",30),(1,"b",90),(2,"a",30),(3,"b",90)] {
        assert_eq!(choose_backfill(&pending,turn),Ok(Some(HistoryRequest {chat_id:Some(id),max_timestamp:Some(before),limit:50})));
    }
    assert_eq!(choose_backfill(&pending[0..1],0),Ok(None));
}

#[test]
fn backfill_observation_filters_raw_stamps_and_refuses_mismatched_page() {
    let mut valid=native(OTHER,Text::Absent);valid.timestamp=Some(5);
    let mut boundary=native(OTHER,Text::Direct("x"));boundary.timestamp=Some(10);
    let mut records=vec![valid;49];records.push(boundary);
    let req=history_request("g",10,50).unwrap();
    assert_eq!(observe_backfill(req,&[chat("g",&records)]),Ok(Cursor::Done));
    records.push(valid);
    assert_eq!(observe_backfill(req,&[chat("g",&records)]),Ok(Cursor::Before(5)));
    assert_eq!(observe_backfill(req,&[chat("g",&records),chat("different",&[])]),Err(HistoryError::DifferentChat));
    assert_eq!(observe_backfill(req,&[]),Ok(Cursor::Done));
}
