use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn execute(input: Value) -> Value {
    execute_pure(&json!({"version":1,"request_id":"timeline-fixture","operation":"archive.timeline_rows","input":input}))
}
fn pair(start: f64, end: f64) -> Value {
    json!([start.to_bits(), end.to_bits()])
}
fn row(start: f64, end: f64, caller: &[usize], assistant: &[usize]) -> Value {
    json!({"start":start.to_bits(),"end":end.to_bits(),"caller":caller,"assistant":assistant})
}

#[test]
fn partitions_real_provider_intervals_with_stable_role_order() {
    let input = json!({"caller":[pair(1.0,3.0),pair(0.0,2.0)],"assistant":[pair(2.0,4.0),pair(4.0,5.0)]});
    assert_eq!(execute(input), json!({"version":1,"request_id":"timeline-fixture","ok":true,
        "result":{"rows":[row(0.0,1.0,&[1],&[]),row(1.0,2.0,&[0,1],&[]),
            row(2.0,3.0,&[0],&[0]),row(3.0,4.0,&[],&[0]),row(4.0,5.0,&[],&[1])]}}));
}

#[test]
fn gaps_duplicates_and_empty_tracks_do_not_invent_speech() {
    let input = json!({"caller":[pair(0.0,0.5),pair(0.0,0.5),pair(2.0,3.0)],"assistant":[pair(0.5,1.5)]});
    assert_eq!(execute(input)["result"], json!({"rows":[row(0.0,0.5,&[0,1],&[]),
        row(0.5,1.5,&[],&[0]),row(2.0,3.0,&[2],&[])]}));
    assert_eq!(execute(json!({"caller":[],"assistant":[]}))["result"],json!({"rows":[]}));
}

#[test]
fn adjacent_floats_and_signed_zero_keep_exact_boundary_semantics() {
    let adjacent = f64::from_bits(1.0f64.to_bits() + 1);
    let input = json!({"caller":[pair(-0.0,1.0),pair(1.0,adjacent)],"assistant":[pair(adjacent,2.0)]});
    assert_eq!(execute(input)["result"], json!({"rows":[row(0.0,1.0,&[0],&[]),
        row(1.0,adjacent,&[1],&[]),row(adjacent,2.0,&[],&[0])]}));
}

#[test]
fn core_rejects_non_numeric_wrong_shape_and_non_speech_intervals() {
    let invalid = json!({"version":1,"request_id":"timeline-fixture","ok":false,"error":{"code":"invalid_request"}});
    for input in [
        json!({"caller":[[true,2]],"assistant":[]}),
        json!({"caller":[pair(1.0,1.0)],"assistant":[]}),
        json!({"caller":[pair(2.0,1.0)],"assistant":[]}),
        json!({"caller":[pair(-1.0,1.0)],"assistant":[]}),
        json!({"caller":[pair(f64::NAN,1.0)],"assistant":[]}),
        json!({"caller":[pair(0.0,f64::INFINITY)],"assistant":[]}),
        json!({"caller":[[1,2,3]],"assistant":[]}),
        json!({"caller":[],"assistant":[],"text":"fixture"}),
    ] {
        assert_eq!(execute(input), invalid);
    }
}
