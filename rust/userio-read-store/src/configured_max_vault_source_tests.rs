use super::*;

#[test]
fn fictional_vault_identity_and_route_fail_closed() {
    let row = MaxRow {
        user_id: "fixture-owner".into(),
        account_id: "max:77".into(),
        max_user_id: "77".into(),
        reference: "connector:aaaaaaaabbbbbbbbcccccccc".into(),
    };
    let valid = serde_json::json!({"provider":"max","kind":"personal","user_id":"fixture-owner","account_id":"max:77","max_user_id":"77","token":"fictional-token","device_id":"fictional-device"});
    let record = decode_record(&serde_json::to_vec(&valid).unwrap(), &row).unwrap();
    for (field, value) in [
        ("provider", "vk"),
        ("kind", "group"),
        ("user_id", "foreign"),
        ("account_id", "max:78"),
        ("max_user_id", "78"),
        ("token", ""),
        ("device_id", ""),
    ] {
        let mut bad = valid.clone();
        bad[field] = value.into();
        assert!(decode_record(&serde_json::to_vec(&bad).unwrap(), &row).is_err());
    }
    assert!(matches!(
        select_process_source(|_| None).unwrap(),
        Route::Direct
    ));
    assert!(matches!(
        select_process_source(|k| (k == "USERIO_MAX_SOCKS").then(|| "127.0.0.1:1080".into()))
            .unwrap(),
        Route::Socks5 { port: 1080, .. }
    ));
    assert!(select_process_source(|k| (k == "USERIO_MAX_SOCKS").then(|| "bad".into())).is_err());
    assert!(select_process_source(
        |k| (k == "USERIO_CONNECTION_SECRETS_DIR").then(|| "/fictional".into())
    )
    .is_err());
    let identity = record.identity();
    assert_eq!(identity.expected_user_id, "77");
    assert_eq!(identity.token, "fictional-token");
    assert_eq!(identity.device_id, "fictional-device");
    assert_eq!(identity.app_version, "26.12.10");
}

#[test]
fn selected_record_drives_existing_init_and_login_wire() {
    use std::{cell::RefCell, rc::Rc, time::Duration};
    use userio_max_adapter::{
        max_session::{BinarySocket, LinkError, SessionError},
        max_wire::{decode, encode, Frame, WireValue as V},
    };
    fn map(values: Vec<(&str, V)>) -> V {
        V::Map(
            values
                .into_iter()
                .map(|(k, v)| (V::Text(k.to_owned()), v))
                .collect(),
        )
    }
    struct Mock {
        sent: Rc<RefCell<Vec<Vec<u8>>>>,
        own: i128,
    }
    struct Socket {
        sent: Rc<RefCell<Vec<Vec<u8>>>>,
        own: i128,
        reply: Option<Vec<u8>>,
    }
    impl ConnectSocket for Mock {
        type Socket = Socket;
        fn connect(&mut self) -> Result<Socket, LinkError> {
            Ok(Socket {
                sent: self.sent.clone(),
                own: self.own,
                reply: None,
            })
        }
    }
    impl BinarySocket for Socket {
        fn send_binary(&mut self, data: &[u8]) -> Result<(), LinkError> {
            let request = decode(data).unwrap();
            self.sent.borrow_mut().push(data.to_vec());
            let payload = match request.opcode {
                6 => map(vec![("ready", V::Bool(true))]),
                19 => map(vec![(
                    "profile",
                    map(vec![("contact", map(vec![("id", V::Integer(self.own))]))]),
                )]),
                _ => return Err(LinkError::Protocol),
            };
            self.reply = Some(
                encode(&Frame {
                    cmd: 1,
                    seq: request.seq,
                    opcode: request.opcode,
                    payload,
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
    let row = MaxRow {
        user_id: "fixture-owner".into(),
        account_id: "max:77".into(),
        max_user_id: "77".into(),
        reference: "connector:aaaaaaaabbbbbbbbcccccccc".into(),
    };
    let raw = serde_json::json!({"provider":"max","kind":"personal","user_id":"fixture-owner","account_id":"max:77","max_user_id":"77","token":"synthetic-fixture-token","device_id":"fixture-device"});
    let record = decode_record(&serde_json::to_vec(&raw).unwrap(), &row).unwrap();
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../userio-max-adapter/tests/fixtures/max_session_legacy_wire.json"
    ))
    .unwrap();
    for own in [77, 78] {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut session = make_session(
            &record,
            Mock {
                sent: sent.clone(),
                own,
            },
        )
        .unwrap();
        assert_eq!(
            session.connect(),
            if own == 77 {
                Ok(())
            } else {
                Err(SessionError::Identity)
            }
        );
        assert_eq!(sent.borrow().len(), 2);
        for (frame, hex) in sent
            .borrow()
            .iter()
            .zip(fixture["success"].as_array().unwrap().iter())
        {
            let actual = frame.iter().map(|b| format!("{b:02x}")).collect::<String>();
            assert_eq!(actual, hex.as_str().unwrap());
        }
    }
}

#[path = "configured_max_ingress_stage_tests.rs"]
mod ingress_stage_tests;
