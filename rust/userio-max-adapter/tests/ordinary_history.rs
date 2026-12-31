use serde_json::{json, Value};
use std::collections::BTreeMap;
use userio_max_adapter::{
    project_catalog, read_chat, read_message, stable_ref_id, ReadError, ReadTransport,
};

struct Mock {
    rows: Vec<Value>,
    calls: Vec<(String, i64)>,
    fail: bool,
}
impl ReadTransport for Mock {
    type Error = &'static str;
    fn history(&mut self, peer: &str, backward: i64) -> Result<Vec<Value>, Self::Error> {
        self.calls.push((peer.into(), backward));
        if self.fail {
            Err("offline")
        } else {
            Ok(self.rows.clone())
        }
    }
}

fn mock(rows: Vec<Value>) -> Mock {
    Mock {
        rows,
        calls: vec![],
        fail: false,
    }
}

#[test]
fn ordinary_history_matches_sdk_fields_and_keeps_provider_order() {
    let mut transport = mock(vec![
        json!({"id":111,"sender":777,"text":"Первое 😀","time":1781704393993_i64}),
        json!({"id":"opaque/id","sender":"self","text":"второе","time":"0"}),
        json!({"id":0,"sender":null,"text":false,"time":0,"out":[1]}),
    ]);
    let result = read_chat(&mut transport, "9001", Some(0), "self").unwrap();
    assert_eq!(transport.calls, vec![("9001".into(), 100)]);
    assert_eq!(
        result,
        vec![
            json!({"chat_id":"9001","id": stable_ref_id("111"),"text":"Первое 😀","sender_id":"777","date":"2026-06-17T13:53:13.993000+00:00","out":false,"media_type":null,"filename":null,"caption":null,"buttons":[],"reply_to_msg_id":null,"provider_message_id":null,"provider_reply_to_message_id":null}),
            json!({"chat_id":"9001","id": stable_ref_id("opaque/id"),"text":"второе","sender_id":"self","date":"1970-01-01T00:00:00+00:00","out":true,"media_type":null,"filename":null,"caption":null,"buttons":[],"reply_to_msg_id":null,"provider_message_id":null,"provider_reply_to_message_id":null}),
            json!({"chat_id":"9001","id": stable_ref_id(""),"text":"","sender_id":"","date":null,"out":true,"media_type":null,"filename":null,"caption":null,"buttons":[],"reply_to_msg_id":null,"provider_message_id":null,"provider_reply_to_message_id":null}),
        ]
    );
    assert_eq!(stable_ref_id("111"), 271444649094209);
    assert_eq!(stable_ref_id(""), 250348346448124);
}

#[test]
fn limit_projection_and_transport_errors_keep_legacy_behavior() {
    let rows = vec![json!({"id":"a"}), json!({"id":"b"}), json!({"id":"c"})];
    for (limit, requested, length) in [
        (None, 100, 3),
        (Some(1), 1, 1),
        (Some(-1), -1, 2),
        (Some(0), 100, 3),
    ] {
        let mut transport = mock(rows.clone());
        assert_eq!(
            read_chat(&mut transport, "p", limit, "").unwrap().len(),
            length
        );
        assert_eq!(transport.calls, vec![("p".into(), requested)]);
    }
    let mut broken = mock(vec![json!({"id":"a"}), json!({"id":"b","time":"bad"})]);
    assert!(matches!(
        read_chat(&mut broken, "p", Some(1), ""),
        Err(ReadError::InvalidField("time"))
    ));
    let mut offline = mock(vec![]);
    offline.fail = true;
    assert_eq!(
        read_chat(&mut offline, "p", None, ""),
        Err(ReadError::Transport("offline"))
    );
    assert_eq!(offline.calls, vec![("p".into(), 100)]);
}

#[test]
fn exact_message_lookup_only_projects_first_match_and_absence() {
    let mut transport = mock(vec![
        json!({"id":"ignored","time":"bad"}),
        json!({"id":"match","sender":42,"time":-1,"text":"first"}),
        json!({"id":"match","time":"bad","text":"duplicate"}),
    ]);
    let found = read_message(&mut transport, "p", stable_ref_id("match"), "42")
        .unwrap()
        .unwrap();
    assert_eq!(found["text"], "first");
    assert_eq!(found["date"], "1969-12-31T23:59:59.999000+00:00");
    assert_eq!(found["out"], true);
    assert_eq!(
        read_message(&mut transport, "p", stable_ref_id("absent"), "42").unwrap(),
        None
    );
    assert_eq!(transport.calls, vec![("p".into(), 100), ("p".into(), 100)]);
}

#[test]
fn catalog_projection_is_ordered_and_keeps_title_kind_unread_rules() {
    let rows = vec![
        json!({"id":null,"title":"skip"}),
        json!({"id":17,"title":"fallback","type":"group_chat","newMessages":-2}),
        json!({"id":"18","type":"CHANNEL_PRIVATE","newMessages":" 4 "}),
        json!({"id":"19","type":"CHAT"}),
    ];
    let titles = BTreeMap::from([("17".into(), "Decorated".into())]);
    assert_eq!(
        project_catalog(&rows, &titles).unwrap(),
        vec![
            json!({"id":"17","title":"Decorated","kind":"group","username":null,"unread_count":0}),
            json!({"id":"18","title":"18","kind":"channel","username":null,"unread_count":4}),
            json!({"id":"19","title":"19","kind":"group","username":null,"unread_count":0}),
        ]
    );
}
