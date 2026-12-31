use super::*;
use crate::telegram_native_event;
use serde_json::{json, Value};

fn scope<'a>(event: &'a UntrustedEvent<'a>) -> ScopeFacts<'a> {
    ScopeFacts {
        event,
        owner: Equality::Equal,
        account: Equality::Equal,
        source: Equality::Equal,
        route: Equality::Equal,
        enabled_read_scope: Equality::Equal,
    }
}
fn receive<'a>(event: &'a UntrustedEvent<'a>) -> ReceiveFacts<'a> {
    ReceiveFacts {
        event,
        completion: ReceiveCompletion::Confirmed,
        owner: Equality::Equal,
        account: Equality::Equal,
        source: Equality::Equal,
        message: Equality::Equal,
        direction: Equality::Equal,
    }
}
fn prior<'a>(event: &'a UntrustedEvent<'a>, state: PriorState) -> PriorFacts<'a> {
    PriorFacts {
        event,
        key: Equality::Equal,
        owner: Equality::Equal,
        account: Equality::Equal,
        source: Equality::Equal,
        state,
    }
}
#[test]
fn exact_legacy_event_observation_reference() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/telegram_event_observations.json"
    ))
    .unwrap();
    for case in cases {
        let event = telegram_native_event::decode(&case["payload"]).unwrap();
        let scoped = scope(&event);
        let receipt = receive(&event);
        let state = if case["prior_kind"] == "watermark" {
            PriorState::Watermark(case["prior_watermark"].as_i64())
        } else {
            PriorState::Origin(if case["existing"].as_bool().unwrap() {
                PriorPresence::Existing
            } else {
                PriorPresence::Absent
            })
        };
        let observed = observe(&event, &scoped, Some(&receipt), Some(&prior(&event, state)));
        let got = match observed {
            Observation::Origin { claim, conflict } => json!({"origin":match claim{
                OriginClaim::Connector=>"connector",OriginClaim::Unattributed=>"unattributed",
                OriginClaim::GapIncomplete=>"incomplete"
            },"conflict":match conflict{
                ConflictObservation::NoExistingRecordObserved=>"no_existing",
                ConflictObservation::ConnectorPrecedenceObserved=>"connector_precedence",
                ConflictObservation::ExistingOriginPreserved=>"preserve"
            }}),
            Observation::OutboxWatermark {
                prior,
                supplied,
                maximum,
            } => json!({"prior":prior,"supplied":supplied,"maximum":maximum}),
            Observation::IncomingNoOriginRecord => json!({"incoming":true}),
            Observation::MissingOrigin => json!({"error":"missing_origin"}),
            Observation::InvalidOrigin => json!({"error":"invalid_origin"}),
            Observation::InvalidReadScope => json!({"error":"read_scope"}),
            Observation::InvalidWatermark => json!({"error":"watermark"}),
            e => panic!("unsupported fixture {e:?}"),
        };
        assert_eq!(got, case["expected"], "{case}");
    }
}
#[test]
fn unconfirmed_or_foreign_receipt_cannot_observe_origin() {
    let payload = json!({"route_id":"telegram","account_id":"telegram:fictional",
        "event":{"cursor":"1","event_type":"new_message","origin":"connector",
            "message":{"outgoing":true,"peer_id":1,"id":2,"message":"fictional","date":"fictional"}}});
    let event = telegram_native_event::decode(&payload).unwrap();
    let foreign = telegram_native_event::decode(&payload).unwrap();
    let facts = scope(&event);
    let receipt = receive(&event);
    let existing = prior(&event, PriorState::Origin(PriorPresence::Existing));
    assert_eq!(
        observe(&event, &facts, None, Some(&existing)),
        Observation::ReceiveRequired
    );
    assert_eq!(
        observe(
            &event,
            &facts,
            Some(&ReceiveFacts {
                completion: ReceiveCompletion::Unavailable,
                ..receive(&event)
            }),
            Some(&existing)
        ),
        Observation::ReceiveRequired
    );
    assert_eq!(
        observe(&event, &facts, Some(&receive(&foreign)), Some(&existing)),
        Observation::ReceiveRefused
    );
    assert_eq!(
        observe(
            &event,
            &ScopeFacts {
                account: Equality::Different,
                ..scope(&event)
            },
            Some(&receipt),
            Some(&existing)
        ),
        Observation::ScopeRefused
    );
    assert_eq!(
        observe(
            &event,
            &facts,
            Some(&receipt),
            Some(&prior(
                &foreign,
                PriorState::Origin(PriorPresence::Existing)
            ))
        ),
        Observation::PriorRefused
    );
    assert_eq!(
        observe(&event, &facts, Some(&receipt), None),
        Observation::PriorRequired
    );
}

#[test]
fn unsupported_read_peer_and_watermark_never_have_a_candidate() {
    for (peer, max, expected) in [
        (json!("١"), json!(1), Observation::InvalidReadScope),
        (
            json!("1"),
            json!(9223372036854775808_u64),
            Observation::UnsupportedWatermark,
        ),
    ] {
        let payload = json!({"route_id":"telegram","account_id":"telegram:fictional",
            "event":{"cursor":"1","event_type":"message_read","inbox":false,"peer_id":peer,"max_id":max}});
        let event = telegram_native_event::decode(&payload).unwrap();
        let scoped = scope(&event);
        let prior = prior(&event, PriorState::Watermark(Some(3)));
        assert_eq!(observe(&event, &scoped, None, Some(&prior)), expected);
    }
}
