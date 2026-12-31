use serde_json::{json, Value};
use std::{cell::RefCell, collections::VecDeque, rc::Rc, time::Duration};
use userio_max_adapter::{
    max_session::{
        original_cid_for_draft, BinarySocket, ConnectSocket, LinkError, MaxSession,
        SelectedIdentity, SessionError,
    },
    max_wire::{decode, encode, Frame, WireValue as V},
};

fn wire(value: &Value) -> V {
    match value {
        Value::Null => V::Nil,
        Value::Bool(v) => V::Bool(*v),
        Value::Number(v) => {
            if let Some(n) = v.as_i64() {
                V::Integer(i128::from(n))
            } else if let Some(n) = v.as_u64() {
                V::Integer(i128::from(n))
            } else {
                V::Float(v.as_f64().unwrap())
            }
        }
        Value::String(v) => V::Text(v.clone()),
        Value::Array(values) => V::Array(values.iter().map(wire).collect()),
        Value::Object(entries) => V::Map(
            entries
                .iter()
                .map(|(key, value)| (V::Text(key.clone()), wire(value)))
                .collect(),
        ),
    }
}
fn field<'a>(value: &'a V, name: &str) -> &'a V {
    let V::Map(entries) = value else {
        panic!("not a map")
    };
    &entries
        .iter()
        .find(|(key, _)| key == &V::Text(name.to_owned()))
        .unwrap()
        .1
}
fn integer(value: &V) -> i128 {
    let V::Integer(value) = value else {
        panic!("not an integer")
    };
    *value
}

struct Shared {
    pages: VecDeque<Value>,
    details: Value,
    calls: Vec<Value>,
    sent: Vec<i16>,
}
#[derive(Clone)]
struct Mock(Rc<RefCell<Shared>>);
struct Socket {
    shared: Rc<RefCell<Shared>>,
    acks: VecDeque<Vec<u8>>,
}
impl ConnectSocket for Mock {
    type Socket = Socket;
    fn connect(&mut self) -> Result<Self::Socket, LinkError> {
        Ok(Socket {
            shared: self.0.clone(),
            acks: VecDeque::new(),
        })
    }
}
impl BinarySocket for Socket {
    fn send_binary(&mut self, data: &[u8]) -> Result<(), LinkError> {
        let frame = decode(data).unwrap();
        let mut state = self.shared.borrow_mut();
        state.sent.push(frame.opcode);
        let payload = match frame.opcode {
            6 => json!({"ready":true}),
            19 => json!({"profile":{"contact":{"id":77}}}),
            49 => {
                let before = integer(field(&frame.payload, "from"));
                let before = if before == 10000 {
                    Value::Null
                } else {
                    json!(i64::try_from(before).unwrap())
                };
                state.calls.push(json!([
                    "history",
                    integer(field(&frame.payload, "chatId")).to_string(),
                    i64::try_from(integer(field(&frame.payload, "backward"))).unwrap(),
                    before
                ]));
                json!({"messages":state.pages.pop_front().unwrap()})
            }
            71 => {
                let V::Array(ids) = field(&frame.payload, "messageIds") else {
                    panic!("message IDs")
                };
                let id = integer(&ids[0]).to_string();
                state.calls.push(json!([
                    "get_message",
                    integer(field(&frame.payload, "chatId")).to_string(),
                    id
                ]));
                let row = state.details.get(&id).cloned().unwrap_or(json!({}));
                json!({"messages":[row]})
            }
            _ => panic!("mutation or unexpected opcode {}", frame.opcode),
        };
        drop(state);
        self.acks.push_back(
            encode(&Frame {
                cmd: 1,
                seq: frame.seq,
                opcode: frame.opcode,
                payload: wire(&payload),
            })
            .unwrap(),
        );
        Ok(())
    }
    fn recv_binary(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, LinkError> {
        self.acks.pop_front().map(Some).ok_or(LinkError::Closed)
    }
    fn close(&mut self) {}
}

#[test]
fn actual_legacy_original_cid_readback_fixtures_never_send_or_accept_text_only() {
    let source: Value =
        serde_json::from_str(include_str!("fixtures/max_original_readback_legacy.json")).unwrap();
    for case in source.as_array().unwrap() {
        let mock = Mock(Rc::new(RefCell::new(Shared {
            pages: case["pages"].as_array().unwrap().iter().cloned().collect(),
            details: case["details"].clone(),
            calls: vec![],
            sent: vec![],
        })));
        let identity = SelectedIdentity {
            token: "synthetic-fixture-token",
            device_id: "fixture-device",
            expected_user_id: "77",
            app_version: "26.12.10",
        };
        let mut session = MaxSession::new(mock.clone(), identity).unwrap();
        let got = session
            .readback_original_cid(0, 123456, "fictional original", 10000, 2)
            .unwrap();
        assert_eq!(
            got.as_deref(),
            case["expected"].as_str(),
            "{}",
            case["name"]
        );
        let state = mock.0.borrow();
        assert_eq!(json!(&state.calls), case["calls"], "{}", case["name"]);
        assert!(state
            .sent
            .iter()
            .all(|opcode| matches!(*opcode, 6 | 19 | 49 | 71)));
    }
}

#[test]
fn original_draft_nonce_binding_refuses_mismatch_before_any_socket() {
    assert_eq!(
        original_cid_for_draft("fictional-draft"),
        Some(4438060549929828)
    );
    let mock = Mock(Rc::new(RefCell::new(Shared {
        pages: VecDeque::new(),
        details: json!({}),
        calls: vec![],
        sent: vec![],
    })));
    let identity = SelectedIdentity {
        token: "synthetic-fixture-token",
        device_id: "fixture-device",
        expected_user_id: "77",
        app_version: "26.12.10",
    };
    let mut session = MaxSession::new(mock.clone(), identity).unwrap();
    assert_eq!(
        session.readback_original_draft(
            0,
            "fictional-draft",
            123456,
            "fictional original",
            10000,
            2
        ),
        Err(SessionError::Configuration)
    );
    assert!(mock.0.borrow().sent.is_empty());
}
