//! Stateful legacy read API over fictional queue, never a real bridge.
use serde_json::Value;
use std::{cell::Cell, collections::VecDeque, rc::Rc};
use userio_read_store::whatsapp_queue_read::{
    NativeWhatsAppQueueRead, WhatsAppBridgeDrain, WhatsAppReadError,
    WhatsAppSdkChatId, WhatsAppSdkReadRequest,
};

struct FictionalQueue {
    calls: Rc<Cell<usize>>,
    batches: VecDeque<Result<Value, &'static str>>,
}

impl WhatsAppBridgeDrain for FictionalQueue {
    type Error = &'static str;

    fn drain_once(&mut self) -> Result<Value, Self::Error> {
        self.calls.set(self.calls.get() + 1);
        self.batches.pop_front().expect("exactly one drain per SDK read")
    }
}

#[test]
fn existing_stateful_sdk_read_matches_captured_legacy_sequence() {
    let fixture: Vec<Value> = serde_json::from_str(include_str!("fixtures/whatsapp_queue_read_v1.json")).unwrap();
    let calls = Rc::new(Cell::new(0));
    let transport = FictionalQueue {
        calls: Rc::clone(&calls),
        batches: fixture.iter().map(|row| {
            if row.get("error").is_some() { Err("fixture transport") }
            else { Ok(row["batch"].clone()) }
        }).collect(),
    };
    let mut native = NativeWhatsAppQueueRead::from_existing_transport(transport);
    for (index, row) in fixture.iter().enumerate() {
        let chat = || WhatsAppSdkChatId::Text(row["chat"].as_str().unwrap().to_owned());
        let request = match row["request"].as_str().unwrap() {
            "list" => WhatsAppSdkReadRequest::ListChats,
            "recent" => WhatsAppSdkReadRequest::Recent { chat:chat(), limit:row["limit"].as_i64() },
            "exact" => WhatsAppSdkReadRequest::Exact { chat:chat(), message_id:row["id"].as_i64().unwrap() },
            _ => panic!("unknown fixture operation"),
        };
        let result = native.read(request);
        if row.get("error").is_some() {
            assert_eq!(result, Err(WhatsAppReadError::Transport("fixture transport")));
        } else {
            assert_eq!(result.unwrap().into_sdk_value(), row["expected"]);
        }
        assert_eq!(calls.get(), index + 1);
    }
}
