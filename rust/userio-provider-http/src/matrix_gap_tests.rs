    use super::*;
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};
    use userio_core::matrix_bound_gap::{read_bound_room_gap, BoundGapReadError, ExistingGapClock};

    struct Clock;
    impl ExistingGapClock for Clock {
        fn remaining_seconds(&mut self) -> Option<f64> {
            Some(45.)
        }
    }
    type Trace = Rc<RefCell<Vec<(String, Duration)>>>;
    struct FakeRunner {
        responses: VecDeque<MatrixHttpResponse>,
        trace: Trace,
    }
    impl MatrixGapRunner for FakeRunner {
        fn fetch(
            &mut self,
            req: &MatrixHttpRequest,
            token: &str,
        ) -> Result<MatrixHttpResponse, MatrixHttpError> {
            assert_eq!(token, "fictional");
            self.trace.borrow_mut().push((req.url.clone(), req.timeout));
            self.responses.pop_front().ok_or(MatrixHttpError::Transport)
        }
    }
    fn event(id: &str, body: &str) -> Value {
        json!({"event_id":id,"sender":"fixture-sender","type":"m.room.message",
               "origin_server_ts":1000,"content":{"msgtype":"m.text","body":body}})
    }
    fn admission() -> ExistingRoomGap {
        ExistingRoomGap {
            account_ref: "fixture-account".into(),
            room_id: "!fixture:example.invalid".into(),
            peer_id: "fixture-peer".into(),
            own_sender: "fixture-own".into(),
            include_own: false,
            start: Some("start /?~".into()),
            prior_sync_bound: "previous".into(),
            remaining_limit: 4,
            timeline_slots: vec![decode_event(&event("$3", "three")).unwrap()],
        }
    }
    fn fixture(responses: Vec<MatrixHttpResponse>) -> (MatrixGapHttpClient, Trace) {
        let trace = Rc::new(RefCell::new(Vec::new()));
        let runner = FakeRunner {
            responses: responses.into(),
            trace: trace.clone(),
        };
        let client = MatrixGapHttpClient::with_runner(
            ExistingMatrixReadConfig {
                homeserver: "https://fixture.invalid/base/".into(),
                token: "fictional".into(),
            },
            admission(),
            Box::new(runner),
        )
        .unwrap();
        (client, trace)
    }
    fn response(status: u16, value: Value) -> MatrixHttpResponse {
        MatrixHttpResponse {
            status,
            body: serde_json::to_vec(&value).unwrap(),
        }
    }

    #[test]
    fn actual_fixed_http_adapter_and_existing_room_projection() {
        let (mut client, trace) = fixture(vec![
            response(200, json!({"chunk":[event("$2","two")],"end":"middle"})),
            response(200, json!({"chunk":[],"end":"first"})),
            response(200, json!({"chunk":[event("$1","one")],"end":"previous"})),
        ]);
        let mut calls = 0;
        let got = read_bound_room_gap(Some(&mut client), Some(&mut Clock), &mut calls).unwrap();
        assert_eq!(calls, 3);
        assert_eq!(
            got["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["body"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["one", "two", "three"]
        );
        let traces = trace.borrow();
        assert_eq!(traces.len(), 3);
        let expected="https://fixture.invalid/base/_matrix/client/v3/rooms/%21fixture%3Aexample.invalid/messages?from=start+%2F%3F~&to=previous&dir=b&limit=4&filter=%7B%22types%22%3A%5B%22m.room.message%22%5D%7D";
        assert_eq!(traces[0].0, expected);
        assert_eq!(traces[0].1, Duration::from_secs(10));
        assert!(traces[1].0.contains("?from=middle&"));
        assert!(traces[2].0.contains("?from=first&"));
    }

    #[test]
    fn redirect_status_nonjson_and_bad_page_refuse_without_retry() {
        for (resp, error) in [
            (response(302, json!({})), MatrixHttpError::RedirectRefused),
            (response(401, json!({})), MatrixHttpError::HttpStatus(401)),
            (
                MatrixHttpResponse {
                    status: 200,
                    body: b"invalid-json".to_vec(),
                },
                MatrixHttpError::InvalidJson,
            ),
            (
                response(200, json!({"chunk":"broken"})),
                MatrixHttpError::InvalidPage,
            ),
        ] {
            let (mut client, trace) = fixture(vec![resp]);
            assert_eq!(
                read_bound_room_gap(Some(&mut client), Some(&mut Clock), &mut 0),
                Err(BoundGapReadError::Transport(error))
            );
            assert_eq!(trace.borrow().len(), 1);
        }
    }

    #[test]
    fn ordinary_raw_codec_matches_legacy_deferred_and_null_slots() {
        assert_eq!(decode_event(&Value::Null).unwrap(), Value::Null);
        let mut ev = event("$fixture", "text");
        ev["origin_server_ts"] = json!("1_000");
        assert_eq!(
            decode_event(&ev).unwrap(),
            json!({
                "event_id":"$fixture","sender":"fixture-sender","timestamp_ms":1000.0,
                "timestamp_invalid":false,"kind":"text","body":"text","original":null
            })
        );
        ev["origin_server_ts"] = json!("invalid");
        ev["content"] = json!([1]);
        let bad = decode_event(&ev).unwrap();
        assert_eq!(bad["timestamp_invalid"], true);
        assert_eq!(bad["kind"], "invalid_message");
        ev["event_id"] = json!(true);
        assert_eq!(decode_event(&ev), Err(MatrixHttpError::InvalidDecodedEvent));
    }

    fn sync_fixture(
        cursor: Option<&str>,
        rooms: &[&str],
        status: u16,
        body: &[u8],
    ) -> (MatrixSyncHttpClient, Trace) {
        let trace = Rc::new(RefCell::new(Vec::new()));
        let client = MatrixSyncHttpClient::with_runner(
            ExistingMatrixReadConfig {
                homeserver: "https://fixture.invalid/base/".into(),
                token: "fictional".into(),
            },
            ExistingMatrixSyncScope {
                room_ids: rooms.iter().map(|id| id.to_string()).collect(),
                prior_sync: cursor.map(str::to_owned),
            },
            Box::new(FakeRunner {
                responses: vec![MatrixHttpResponse {
                    status,
                    body: body.to_vec(),
                }]
                .into(),
                trace: trace.clone(),
            }),
        )
        .unwrap();
        (client, trace)
    }

    #[test]
    fn native_sync_preserves_room_order_selection_and_gap_receipt() {
        let body = br#"{"next_batch":"next","rooms":{"join":{
            "z":{"timeline":{"limited":true,"prev_batch":"older","events":[null,{"type":"m.room.message","event_id":"$z","sender":"fixture","content":{"msgtype":"m.text","body":"Z"}}]}},
            "foreign":{"timeline":null},
            "a":{"timeline":{"events":[]}}
        }}}"#;
        let (mut client, trace) = sync_fixture(Some("prior /?~"), &["z", "a"], 200, body);
        let receipt = client.read().unwrap();
        assert_eq!(receipt.next_batch, "next");
        assert_eq!(
            receipt
                .timelines
                .iter()
                .map(|r| r.room_id.as_str())
                .collect::<Vec<_>>(),
            vec!["z", "a"]
        );
        assert!(receipt.timelines[0].limited);
        assert_eq!(receipt.timelines[0].prev_batch.as_deref(), Some("older"));
        assert_eq!(receipt.timelines[0].events[0], Value::Null);
        assert_eq!(receipt.timelines[0].events[1]["body"], "Z");
        assert!(!receipt.timelines[1].limited);
        assert_eq!(
            *trace.borrow(),
            vec![(
                "https://fixture.invalid/base/_matrix/client/v3/sync?timeout=0&since=prior+%2F%3F~"
                    .into(),
                Duration::from_secs(30)
            )]
        );
    }

    #[test]
    fn host_sync_keeps_selected_raw_slots_and_one_fixed_get() {
        let body = br#"{"next_batch":"next","rooms":{"join":{
                "z":{"timeline":{"limited":true,"prev_batch":"older","events":[{"type":"m.room.message","event_id":"$z","content":{"msgtype":"m.text","body":"Z"}}]}},
                "foreign":{"timeline":{"events":[{"opaque":"foreign"}]}},
                "a":{"timeline":{"events":[]}}
            }}}"#;
        let (mut client, trace) = sync_fixture(Some("prior"), &["z", "a"], 200, body);
        let receipt = client.read_host_timelines().unwrap();
        assert_eq!(
            receipt
                .timelines
                .iter()
                .map(|r| r.room_id.as_str())
                .collect::<Vec<_>>(),
            vec!["z", "a"]
        );
        assert_eq!(receipt.timelines[0].events[0]["content"]["body"], "Z");
        assert!(receipt.timelines[0].limited);
        assert_eq!(trace.borrow().len(), 1);
        assert!(trace.borrow()[0]
            .0
            .ends_with("/_matrix/client/v3/sync?timeout=0&since=prior"));
    }

    #[test]
    fn native_sync_initial_receipt_only_and_empty_existing_cursor() {
        let (mut client, trace) = sync_fixture(
            None,
            &["*"],
            200,
            br#"{"next_batch":"n","rooms":{"join":{"bad":{"timeline":null}}}}"#,
        );
        assert_eq!(
            client.read().unwrap(),
            MatrixSyncReceipt {
                next_batch: "n".into(),
                timelines: vec![]
            }
        );
        assert_eq!(
            trace.borrow()[0].0,
            "https://fixture.invalid/base/_matrix/client/v3/sync?timeout=0"
        );
        let (mut client, _) = sync_fixture(
            Some(""),
            &["*"],
            200,
            br#"{"next_batch":"n","rooms":{"join":{"z":{"timeline":{"limited":true}},"a":{}}}}"#,
        );
        let receipt = client.read().unwrap();
        assert_eq!(receipt.timelines.len(), 2);
        assert!(!receipt.timelines[0].limited);
    }

    #[test]
    fn native_sync_invalid_page_and_status_no_retry() {
        for (status, body, expected) in [
            (401, &b"{}"[..], MatrixHttpError::HttpStatus(401)),
            (
                200,
                &b"{\"next_batch\":0}"[..],
                MatrixHttpError::InvalidPage,
            ),
            (
                200,
                &b"{\"next_batch\":\"n\",\"rooms\":{\"join\":[]}}"[..],
                MatrixHttpError::InvalidPage,
            ),
            (200, &b"bad"[..], MatrixHttpError::InvalidJson),
        ] {
            let (mut client, trace) = sync_fixture(None, &["*"], status, body);
            assert_eq!(client.read(), Err(expected));
            assert_eq!(trace.borrow().len(), 1);
        }
    }

    #[test]
    fn host_gap_receipt_retains_raw_slots_and_shared_call_count() {
        let config = || ExistingMatrixReadConfig {
            homeserver: "https://fixture.invalid/base/".into(),
            token: "fictional".into(),
        };
        let mut scope = admission();
        scope.peer_id = scope.room_id.clone();
        scope.timeline_slots.clear();
        let rooms = vec![scope.room_id.clone()];
        let trace = Rc::new(RefCell::new(Vec::new()));
        let older = event("$1", "one");
        let later = event("$2", "two");
        let runner = Box::new(FakeRunner {
            responses: vec![
                response(200, json!({"chunk":[later.clone()],"end":"middle"})),
                response(
                    200,
                    json!({"chunk":[Value::Null,older.clone()],"end":"previous"}),
                ),
            ]
            .into(),
            trace: trace.clone(),
        });
        let receipt =
            read_host_gap_with_runner(config(), rooms.clone(), scope.clone(), 7, 45., runner).unwrap();
        assert_eq!(
            receipt,
            json!({"room_id":scope.room_id,"stop":"previous","events":[older,Value::Null,later],"calls":9})
        );
        assert_eq!(trace.borrow().len(), 2);
        let refused = Box::new(FakeRunner {
            responses: VecDeque::new(),
            trace: trace.clone(),
        });
        assert_eq!(
            read_host_gap_with_runner(
                config(),
                vec!["foreign".into()],
                scope.clone(),
                9,
                45.,
                refused
            ),
            Err(MatrixHttpError::ScopeMismatch)
        );
        let limited = Box::new(FakeRunner {
            responses: VecDeque::new(),
            trace: trace.clone(),
        });
        assert_eq!(
            read_host_gap_with_runner(config(), rooms, scope, 64, 45., limited),
            Err(MatrixHttpError::ScopeMismatch)
        );
        assert_eq!(trace.borrow().len(), 2);
    }
