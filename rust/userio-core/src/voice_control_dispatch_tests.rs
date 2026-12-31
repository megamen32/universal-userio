use super::*;
#[test]
fn actual_legacy_routes_and_opaque_original_fields() {
    for (action,route) in [
        ("question_call",ControlRoute::Question),("question_call_probe",ControlRoute::Question),
        ("matrix_transport",ControlRoute::MatrixTransport),("matrix_answer_transport",ControlRoute::MatrixAnswerTransport),
        ("telegram_transport",ControlRoute::TelegramTransport),("prepare_incoming",ControlRoute::PrepareIncoming),
        ("legacy-other",ControlRoute::Prepare),("",ControlRoute::Prepare),
    ] {
        let request=serde_json::json!({"action":action,"call":{"fixture":1},"claimed_owner":true});
        let line=serde_json::to_string(&request).unwrap()+"\n";
        let (actual,payload)=decode_control_request(line.as_bytes()).unwrap();
        assert_eq!(actual,route);
        assert_eq!(payload,request);
    }
    for line in [br#"{"message":"fixture"}"#.as_slice(),br#"{"action":null}"#.as_slice(),
                 br#"{"action":true}"#.as_slice(),br#"{"action":12}"#.as_slice()] {
        assert_eq!(decode_control_request(line).unwrap().0,ControlRoute::Prepare);
    }
}
#[test]
fn malformed_nonobject_unhashable_action_and_framing_refuse() {
    for line in [b"not json".as_slice(),b"[]".as_slice(),br#"{"action":[]}"#.as_slice(),
                 br#"{"action":{}}"#.as_slice(),b"{}\n{}\n".as_slice()] {
        assert!(decode_control_request(line).is_err());
    }
    assert!(decode_control_request(&vec![b' ';MAX_LINE+1]).is_err());
}

#[test]
fn existing_worker_pipe_frames_validate_only_accepted_types_and_keep_limit() {
    for kind in ["rpc_result", "telegram_update", "hangup"] {
        let raw = format!(r#"{{"type":"{kind}"}}"#);
        assert!(validate_voice_transport_frame("telegram_control", raw.as_bytes()).is_ok());
        assert!(validate_voice_transport_frame("matrix_control", raw.as_bytes()).is_err());
    }
    assert!(validate_voice_transport_frame(
        "matrix_control",
        b"{\"type\":\"matrix_crypto_result\"}\r\n"
    )
    .is_ok());
    assert!(validate_voice_transport_frame("telegram_event", b"[]\n").is_ok());
    assert!(validate_voice_transport_frame("matrix_event", b"invalid").is_err());
    let mut raw = vec![b' '; 65535];
    raw.push(b'0');
    assert!(validate_voice_transport_frame("matrix_event", &raw).is_ok());
    raw.push(b'\n');
    assert!(validate_voice_transport_frame("matrix_event", &raw).is_err());
}

#[test]
fn shared_matrix_crypto_receipt_matches_exact_pending_request(){
    let raw=br#"{"type":"matrix_crypto_result","request_id":"fixture","result":{"device_id":"synthetic","keys":[]}}"#;
    assert_eq!(decode_matrix_crypto_response(raw,"fixture").unwrap()["device_id"],"synthetic");
    assert!(decode_matrix_crypto_response(raw,"foreign").is_err());
    assert!(decode_matrix_crypto_response(br#"{"type":"matrix_crypto_result","request_id":"fixture","error":"failure","result":{}}"#,"fixture").is_err());
    assert!(decode_matrix_crypto_response(br#"{"type":"matrix_crypto_result","request_id":"fixture"}"#,"fixture").is_err());
    assert!(decode_matrix_crypto_response(&vec![b' ';65537],"fixture").is_err());
}
