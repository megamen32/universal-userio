use super::*;
use crate::named_dot_route::MissingActualHostAdmission;
#[test]
fn actual_legacy_incoming_frame_ignores_caller_claimed_host_and_owner() {
    let frame=br#"{"action":"prepare_incoming","caller_number":"+1 (202) 555-0124","host_route_admitted":true,"agent_context":{"call_mode":"incoming"},"message":"fictional"}"#;
    let mut line = frame.to_vec();
    line.push(b'\n');
    let parsed = parse_incoming_request(&line, FrameEnd::Newline).unwrap();
    assert_eq!(parsed.caller, "+1 (202) 555-0124");
    let roster = "First First fixture.invalid:9000:9001; Second Second fixture.invalid:9002:9003";
    let map = MapInput::Present("12025550124 Second");
    assert_eq!(
        parsed.project_route("+12025550123", false, map, roster, Some("First")),
        Ok(IncomingPlan::OrdinaryGuest)
    );
    assert_eq!(
        parsed.project_route("+12025550123", true, map, roster, Some("First")),
        Ok(IncomingPlan::NamedGuest {
            roster_index: 1,
            missing_host_admission: MissingActualHostAdmission,
            skip_qa_promotion: true,
            remember_redial: false,
            use_owner_keys: false
        })
    );
    assert_eq!(
        parse_incoming_request(frame, FrameEnd::Eof).unwrap(),
        parsed
    );
    for line in [
        br#"{"action":"prepare_incoming"}"#.as_slice(),
        br#"{"action":"prepare_incoming","caller_number":null}"#,
        br#"{"action":"prepare_incoming","caller_number":false}"#,
        br#"{"action":"prepare_incoming","caller_number":0}"#,
        br#"{"action":"prepare_incoming","caller_number":[]}"#,
        br#"{"action":"prepare_incoming","caller_number":{}}"#,
    ] {
        assert_eq!(
            parse_incoming_request(line, FrameEnd::Eof).unwrap().caller,
            ""
        );
    }
}
#[test]
fn actual_incoming_only_refuses_other_operations_malformed_and_oversize() {
    for line in [
        br#"{"action":"question_call"}"#.as_slice(),
        br#"{"action":"matrix_transport"}"#,
        br#"{"action":"prepare"}"#,
        br#"{}"#,
    ] {
        assert_eq!(
            parse_incoming_request(line, FrameEnd::Eof),
            Err(FrameError::WrongAction)
        );
    }
    assert_eq!(
        parse_incoming_request(b"[]", FrameEnd::Eof),
        Err(FrameError::InvalidJson)
    );
    assert_eq!(
        parse_incoming_request(b"{", FrameEnd::Eof),
        Err(FrameError::InvalidJson)
    );
    assert_eq!(
        parse_incoming_request(&[0xff], FrameEnd::Eof),
        Err(FrameError::InvalidJson)
    );
    assert_eq!(
        parse_incoming_request(
            br#"{"action":"prepare_incoming","caller_number":42}"#,
            FrameEnd::Eof
        ),
        Err(FrameError::UnsupportedCaller)
    );
    assert_eq!(
        parse_incoming_request(b"{}\n{}", FrameEnd::Eof),
        Err(FrameError::InvalidFraming)
    );
    assert_eq!(
        parse_incoming_request(b"{}", FrameEnd::Newline),
        Err(FrameError::InvalidFraming)
    );
    let large = vec![b' '; 65537];
    assert_eq!(
        parse_incoming_request(&large, FrameEnd::Eof),
        Err(FrameError::TooLarge)
    );
    let mut bound = br#"{"action":"prepare_incoming"}"#.to_vec();
    bound.resize(65536, b' ');
    bound.push(b'\n');
    assert!(parse_incoming_request(&bound, FrameEnd::Newline).is_ok());
}

#[test]
fn observed_stream_end_and_boundary_feed_the_existing_json_and_route_parser() {
    use std::io::{BufReader, Cursor};

    let first = br#"{"action":"prepare_incoming","caller_number":"+1 (202) 555-0124","host_route_admitted":true}"#;
    let mut both = first.to_vec();
    both.push(b'\n');
    both.extend_from_slice(br#"{"action":"prepare"}"#);
    let mut stream = BufReader::with_capacity(3, Cursor::new(both));
    let parsed = read_incoming_request(&mut stream).unwrap();
    let roster = "First First fixture.invalid:9000:9001; Second Second fixture.invalid:9002:9003";
    let map = MapInput::Present("12025550124 Second");
    assert_eq!(
        parsed.project_route("+12025550123", false, map, roster, Some("First")),
        Ok(IncomingPlan::OrdinaryGuest)
    );
    assert_eq!(
        read_incoming_request(&mut stream),
        Err(FrameError::WrongAction)
    );
    assert_eq!(
        read_incoming_request(&mut stream),
        Err(FrameError::InvalidJson)
    );
    assert_eq!(
        read_incoming_request(&mut Cursor::new(vec![b' '; 65537])),
        Err(FrameError::TooLarge)
    );
}

#[test]
fn observed_async_readline_caller_is_a_parse_result_not_host_proof() {
    let line = b"{\"action\":\"prepare_incoming\",\"caller_number\":\"fixture\",\"host_route_admitted\":true}\n";
    assert_eq!(decode_observed_incoming_caller(line).unwrap(), "fixture");
    assert_eq!(decode_observed_incoming_caller(&line[..line.len()-1]).unwrap(), "fixture");
    assert_eq!(decode_observed_incoming_caller(br#"{"action":"prepare_incoming","caller_number":false}"#).unwrap(), "");
    assert_eq!(decode_observed_incoming_caller(br#"{"action":"matrix_transport"}"#), Err(FrameError::WrongAction));
    assert_eq!(decode_observed_incoming_caller(br#"{"action":"prepare_incoming","caller_number":42}"#), Err(FrameError::UnsupportedCaller));
    assert_eq!(decode_observed_incoming_caller(b"{}\n{}\n"), Err(FrameError::InvalidFraming));
    assert_eq!(decode_observed_incoming_caller(&vec![b' '; 65537]), Err(FrameError::TooLarge));
}
