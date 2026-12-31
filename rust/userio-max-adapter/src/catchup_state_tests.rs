use super::*;
use serde_json::{json, Value};

fn stamps(value: &Value) -> Vec<i64> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect()
}

#[test]
fn actual_legacy_bounded_catchup_state_reference() {
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/max_catchup_state.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let previous = case["previous"]
            .as_i64()
            .map_or(PreviousCursor::Missing, PreviousCursor::Present);
        let mut state = CatchupState::begin(previous, &stamps(&case["initial"])).unwrap();
        let elapsed = case["elapsed"].as_array().unwrap();
        let pages = case["pages"].as_array().unwrap();
        let mut requests = Vec::new();
        loop {
            let time = elapsed
                .get(requests.len())
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let Some(hint) = state.next(time).unwrap() else {
                break;
            };
            let index = requests.len();
            requests.push(json!([hint.before, hint.backward]));
            state
                .observe(hint, PageObservation::Timestamps(&stamps(&pages[index])))
                .unwrap();
        }
        let plan = state.plan().unwrap();
        assert_eq!(json!(requests), case["requests"], "{case}");
        assert_eq!(
            json!(plan.ordered_positions),
            case["ordered_positions"],
            "{case}"
        );
        assert_eq!(
            json!(plan.candidate_cursor),
            case["candidate_cursor"],
            "{case}"
        );
        assert_eq!(json!(plan.reached), case["reached"], "{case}");
    }
}

#[test]
fn pending_failed_wrong_page_and_oversize_never_emit_cursor_candidate() {
    assert!(matches!(
        CatchupState::begin(PreviousCursor::Missing, &[1; 101]),
        Err(CatchupError::PageTooLarge)
    ));
    let mut state = CatchupState::begin(PreviousCursor::Present(0), &[10]).unwrap();
    let hint = state.next(1.0).unwrap().unwrap();
    assert_eq!(state.plan(), Err(CatchupError::Incomplete));
    assert_eq!(
        state.observe(hint, PageObservation::Unavailable),
        Err(CatchupError::Unavailable)
    );
    assert_eq!(state.plan(), Err(CatchupError::Failed));

    let mut state = CatchupState::begin(PreviousCursor::Present(0), &[10]).unwrap();
    let hint = state.next(1.0).unwrap().unwrap();
    assert_eq!(
        state.observe(
            PageHint {
                before: hint.before - 1,
                backward: 100
            },
            PageObservation::Timestamps(&[0])
        ),
        Err(CatchupError::UnexpectedPage)
    );
    assert_eq!(state.plan(), Err(CatchupError::Failed));

    let mut state = CatchupState::begin(PreviousCursor::Present(0), &[10]).unwrap();
    let hint = state.next(1.0).unwrap().unwrap();
    assert_eq!(
        state.observe(hint, PageObservation::Timestamps(&[1; 101])),
        Err(CatchupError::PageTooLarge)
    );
    assert_eq!(state.plan(), Err(CatchupError::Failed));
}
