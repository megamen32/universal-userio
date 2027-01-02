use std::{cell::RefCell, collections::VecDeque, rc::Rc, time::Duration};
use userio_max_adapter::{
    max_session::{
        BinarySocket, ConnectSocket, LinkError, MaxSession, SelectedIdentity, SendError,
        SessionError,
    },
    max_wire::{decode, encode, Frame, WireValue as V},
};

fn text(value: &str) -> V {
    V::Text(value.to_owned())
}
fn map(items: Vec<(&str, V)>) -> V {
    V::Map(
        items
            .into_iter()
            .map(|(key, value)| (text(key), value))
            .collect(),
    )
}
fn fixture(name: &str) -> Vec<Vec<u8>> {
    let source: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/max_session_legacy_wire.json")).unwrap();
    source[name]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| {
            value
                .as_str()
                .unwrap()
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect()
        })
        .collect()
}
fn reply(cmd: u8, seq: i16, opcode: i16, payload: V) -> Vec<u8> {
    encode(&Frame {
        cmd,
        seq,
        opcode,
        payload,
    })
    .unwrap()
}

#[derive(Clone, Copy)]
enum Mode {
    Normal,
    Lost,
    Auth,
    WrongIdentity,
    ForeignReceipt,
}
struct Shared {
    mode: Mode,
    connections: usize,
    sent: Vec<Vec<u8>>,
}
#[derive(Clone)]
struct MockConnector(Rc<RefCell<Shared>>);
impl MockConnector {
    fn new(mode: Mode) -> Self {
        Self(Rc::new(RefCell::new(Shared {
            mode,
            connections: 0,
            sent: vec![],
        })))
    }
}
struct Socket {
    shared: Rc<RefCell<Shared>>,
    responses: VecDeque<Vec<u8>>,
}
impl ConnectSocket for MockConnector {
    type Socket = Socket;
    fn connect(&mut self) -> Result<Self::Socket, LinkError> {
        self.0.borrow_mut().connections += 1;
        Ok(Socket {
            shared: self.0.clone(),
            responses: VecDeque::new(),
        })
    }
}
impl BinarySocket for Socket {
    fn send_binary(&mut self, data: &[u8]) -> Result<(), LinkError> {
        let frame = decode(data).map_err(|_| LinkError::Protocol)?;
        let mode = self.shared.borrow().mode;
        self.shared.borrow_mut().sent.push(data.to_vec());
        let payload = match frame.opcode {
            6 => map(vec![("ready", V::Bool(true))]),
            19 if matches!(mode, Mode::Auth) => {
                self.responses.push_back(reply(
                    3,
                    frame.seq,
                    frame.opcode,
                    map(vec![("error", text("login.token"))]),
                ));
                return Ok(());
            }
            19 => map(vec![(
                "profile",
                map(vec![(
                    "contact",
                    map(vec![(
                        "id",
                        V::Integer(if matches!(mode, Mode::WrongIdentity) {
                            78
                        } else {
                            77
                        }),
                    )]),
                )]),
            )]),
            49 => {
                self.responses.push_back(reply(
                    1,
                    999,
                    49,
                    map(vec![("messages", V::Array(vec![]))]),
                ));
                self.responses
                    .push_back(reply(0, 0, 128, map(vec![("event", text("fixture"))])));
                self.responses
                    .push_back(reply(0, 0, 136, map(vec![("fileId", V::Integer(42))])));
                map(vec![(
                    "messages",
                    V::Array(vec![map(vec![
                        ("id", V::Integer(5)),
                        ("text", text("fixture")),
                    ])]),
                )])
            }
            64 if matches!(mode, Mode::Lost) => return Err(LinkError::Transport),
            64 => map(vec![
                (
                    "chatId",
                    V::Integer(if matches!(mode, Mode::ForeignReceipt) {
                        9
                    } else {
                        0
                    }),
                ),
                ("message", map(vec![("id", V::Integer(124))])),
            ]),
            71 => map(vec![(
                "messages",
                V::Array(vec![map(vec![
                    ("id", V::Integer(124)),
                    ("sender", V::Integer(77)),
                    ("text", text("fictional")),
                ])]),
            )]),
            _ => panic!("unexpected opcode {}", frame.opcode),
        };
        self.responses
            .push_back(reply(1, frame.seq, frame.opcode, payload));
        Ok(())
    }
    fn recv_binary(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, LinkError> {
        self.responses
            .pop_front()
            .map(Some)
            .ok_or(LinkError::Closed)
    }
    fn close(&mut self) {}
}
fn identity() -> SelectedIdentity<'static> {
    SelectedIdentity {
        token: "synthetic-fixture-token",
        device_id: "fixture-device",
        expected_user_id: "77",
        app_version: "26.12.10",
    }
}

#[test]
fn actual_legacy_handshake_history_send_and_readback_wire_sequence() {
    let connector = MockConnector::new(Mode::Normal);
    let mut session = MaxSession::new(connector.clone(), identity()).unwrap();
    session.connect().unwrap();
    assert_eq!(
        session.history(0, 200, 1000).unwrap(),
        vec![map(vec![("id", V::Integer(5)), ("text", text("fixture"))])]
    );
    assert_eq!(
        session.dispatch(Duration::from_secs(1)).unwrap(),
        Some(map(vec![("event", text("fixture"))]))
    );
    assert_eq!(
        session.ready_file_ids().iter().cloned().collect::<Vec<_>>(),
        vec!["42"]
    );
    let receipt = session.send_original_text(0, "fictional", 123456).unwrap();
    assert_eq!(receipt.peer_id, 0);
    assert_eq!(receipt.message_id, 124);
    assert_eq!(
        session.get_message(0, 124).unwrap(),
        Some(map(vec![
            ("id", V::Integer(124)),
            ("sender", V::Integer(77)),
            ("text", text("fictional"))
        ]))
    );
    let state = connector.0.borrow();
    assert_eq!(state.connections, 2);
    assert_eq!(state.sent, fixture("success"));
}

#[test]
fn lost_send_never_reconnects_or_replays_original_cid() {
    let connector = MockConnector::new(Mode::Lost);
    let mut session = MaxSession::new(connector.clone(), identity()).unwrap();
    assert_eq!(
        session.send_original_text(0, "fictional", 123456),
        Err(SendError::Unknown)
    );
    let state = connector.0.borrow();
    assert_eq!(state.connections, 1);
    assert_eq!(state.sent, fixture("lost"));
}

#[test]
fn token_and_foreign_identity_preflight_prevent_any_submission() {
    let connector = MockConnector::new(Mode::Auth);
    let mut session = MaxSession::new(connector.clone(), identity()).unwrap();
    assert_eq!(session.connect(), Err(SessionError::AuthenticationRequired));
    assert_eq!(
        session.send_original_text(0, "fictional", 123456),
        Err(SendError::NotSubmitted)
    );
    assert_eq!(connector.0.borrow().sent, fixture("auth"));
    assert_eq!(connector.0.borrow().connections, 1);

    let connector = MockConnector::new(Mode::WrongIdentity);
    let mut session = MaxSession::new(connector.clone(), identity()).unwrap();
    assert_eq!(
        session.send_original_text(0, "fictional", 123456),
        Err(SendError::NotSubmitted)
    );
    assert_eq!(connector.0.borrow().sent.len(), 2);
}
#[test]
fn foreign_receipt_is_unknown_and_never_replayed() {
    let connector = MockConnector::new(Mode::ForeignReceipt);
    let mut session = MaxSession::new(connector.clone(), identity()).unwrap();
    assert_eq!(
        session.send_original_text(0, "fictional", 123456),
        Err(SendError::Unknown)
    );
    assert_eq!(connector.0.borrow().sent, fixture("lost"));
}
