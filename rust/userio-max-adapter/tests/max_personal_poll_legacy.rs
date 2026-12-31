use std::{cell::RefCell, rc::Rc, time::Duration};
use userio_max_adapter::{
    max_session::{
        BinarySocket, ConnectSocket, LinkError, MaxSession, SelectedIdentity, SessionError,
    },
    max_wire::{decode, encode, Frame, WireValue as V},
};
fn map(items: Vec<(&str, V)>) -> V {
    V::Map(
        items
            .into_iter()
            .map(|(k, v)| (V::Text(k.to_owned()), v))
            .collect(),
    )
}
fn field<'a>(v: &'a V, k: &str) -> &'a V {
    match v {
        V::Map(items) => items
            .iter()
            .find_map(|(name, v)| (name == &V::Text(k.into())).then_some(v))
            .unwrap(),
        _ => panic!("map"),
    }
}
fn int(v: &V) -> i128 {
    match v {
        V::Integer(n) => *n,
        _ => panic!("int"),
    }
}
#[derive(Clone)]
struct Mock {
    sent: Rc<RefCell<Vec<String>>>,
    mode: &'static str,
}
struct Socket {
    mock: Mock,
    reply: Option<Vec<u8>>,
}
impl ConnectSocket for Mock {
    type Socket = Socket;
    fn connect(&mut self) -> Result<Socket, LinkError> {
        Ok(Socket {
            mock: self.clone(),
            reply: None,
        })
    }
}
impl BinarySocket for Socket {
    fn send_binary(&mut self, data: &[u8]) -> Result<(), LinkError> {
        let req = decode(data).unwrap();
        self.mock
            .sent
            .borrow_mut()
            .push(data.iter().map(|b| format!("{b:02x}")).collect());
        let reply = match req.opcode {
            6 => map(vec![("ready", V::Bool(true))]),
            19 => map(vec![(
                "profile",
                map(vec![(
                    "contact",
                    map(vec![(
                        "id",
                        V::Integer(if self.mock.mode == "foreign" { 78 } else { 77 }),
                    )]),
                )]),
            )]),
            53 => map(vec![(
                "chats",
                V::Array(vec![map(vec![
                    ("id", V::Integer(9)),
                    ("type", V::Text("DIALOG".into())),
                    ("title", V::Text("fictional".into())),
                ])]),
            )]),
            49 => {
                assert_eq!(int(field(&req.payload, "chatId")), 9);
                let from = int(field(&req.payload, "from"));
                let times = match from {
                    1000 => vec![300, 200],
                    _ if self.mock.mode == "incomplete" => vec![from],
                    199 => vec![100, 150],
                    _ => vec![],
                };
                map(vec![(
                    "messages",
                    V::Array(
                        times
                            .into_iter()
                            .map(|v| {
                                map(vec![
                                    ("id", V::Integer(v)),
                                    ("sender", V::Integer(88)),
                                    ("text", V::Text("fixture".into())),
                                    ("time", V::Integer(v)),
                                ])
                            })
                            .collect(),
                    ),
                )])
            }
            _ => return Err(LinkError::Protocol),
        };
        self.reply = Some(
            encode(&Frame {
                cmd: 1,
                seq: req.seq,
                opcode: req.opcode,
                payload: reply,
            })
            .unwrap(),
        );
        Ok(())
    }
    fn recv_binary(&mut self, _: Duration) -> Result<Option<Vec<u8>>, LinkError> {
        Ok(self.reply.take())
    }
    fn close(&mut self) {}
}
fn new(mode: &'static str) -> (MaxSession<'static, Mock>, Rc<RefCell<Vec<String>>>) {
    let sent = Rc::new(RefCell::new(Vec::new()));
    let session = MaxSession::new(
        Mock {
            sent: sent.clone(),
            mode,
        },
        SelectedIdentity {
            token: "synthetic-fixture-token",
            device_id: "fixture-device",
            expected_user_id: "77",
            app_version: "26.12.10",
        },
    )
    .unwrap();
    (session, sent)
}
#[test]
fn actual_legacy_personal_catalog_and_catchup_frames() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/max_personal_poll_legacy.json")).unwrap();
    for mode in ["initial", "catchup", "incomplete", "foreign"] {
        let (session, sent) = new(mode);
        let mut verify = || Ok(());
        let begun = session.start_personal_poll(|| Ok(1000), &mut verify);
        if mode == "foreign" {
            assert!(matches!(begun, Err(SessionError::Identity)));
        } else {
            let mut poll = begun.unwrap();
            let mut read = |peer| {
                assert_eq!(peer, 9);
                Ok((mode != "initial").then(|| "100".to_owned()))
            };
            let observed = poll
                .next(|| Ok(1000), &mut verify, &mut read)
                .unwrap()
                .unwrap();
            assert_eq!(observed.peer_id, 9);
            assert_eq!(
                observed
                    .raw_rows
                    .iter()
                    .map(|v| int(field(v, "id")) as i64)
                    .collect::<Vec<_>>(),
                serde_json::from_value::<Vec<i64>>(fixture[mode]["ordered"].clone()).unwrap()
            );
            assert_eq!(
                observed.candidate_cursor,
                fixture[mode]["candidate"].as_i64()
            );
            assert!(poll
                .next(|| Ok(1000), &mut verify, &mut read)
                .unwrap()
                .is_none());
        }
        assert_eq!(
            *sent.borrow(),
            serde_json::from_value::<Vec<String>>(fixture[mode]["frames"].clone()).unwrap()
        );
    }
}
#[test]
fn changed_scope_or_cursor_never_yields_peer_observation_or_advances_to_next() {
    let (session, sent) = new("catchup");
    let mut verify = || Ok(());
    let mut poll = session
        .start_personal_poll(|| Ok(1000), &mut verify)
        .unwrap();
    let mut reads = 0;
    let mut cursor = |_| {
        reads += 1;
        Ok(Some(if reads == 1 { "100" } else { "200" }.into()))
    };
    assert!(poll.next(|| Ok(1000), &mut verify, &mut cursor).is_err());
    let count = sent.borrow().len();
    assert!(poll.next(|| Ok(1000), &mut verify, &mut cursor).is_err());
    assert_eq!(sent.borrow().len(), count);
    let (session, sent) = new("initial");
    let mut poll = session
        .start_personal_poll(|| Ok(1000), &mut verify)
        .unwrap();
    let before = sent.borrow().len();
    let mut refused = || Err(SessionError::Configuration);
    assert!(poll
        .next(|| Ok(1000), &mut refused, &mut |_| Ok(None))
        .is_err());
    assert_eq!(sent.borrow().len(), before);
}
