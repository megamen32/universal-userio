use super::*;
use serde_json::{json, Value};

fn facts(v: &Value) -> Vec<Ordinal> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|value| {
            if let Some(number) = value.as_i64() {
                Ordinal::ExactInt(number)
            } else if value.is_null() || value.is_boolean() || value.is_f64() {
                Ordinal::IgnoredComparable
            } else {
                Ordinal::Unsupported
            }
        })
        .collect()
}

#[test]
fn actual_legacy_personal_and_community_catchup_reference() {
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/vk_registered_catchup.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let mode = if case["mode"] == "personal" {
            Mode::Personal
        } else {
            Mode::Community
        };
        let previous = case["previous"].as_i64().unwrap();
        let initial = facts(&case["initial"]);
        let mut requests = Vec::new();
        let result = CatchupState::begin(mode, previous, &initial).and_then(|mut state| {
            loop {
                let Some(hint) = state.next()? else {
                    break;
                };
                let index = requests.len();
                requests.push(json!([hint.offset, hint.count]));
                state.observe(
                    hint,
                    PageObservation::Ordinals(&facts(&case["pages"][index])),
                )?;
            }
            state.plan()
        });
        assert_eq!(json!(requests), case["requests"], "{case}");
        if case["error"] == true {
            assert!(result.is_err(), "{case}");
            continue;
        }
        let plan = result.unwrap();
        assert_eq!(
            json!(plan.selected_positions),
            case["selected_positions"],
            "{case}"
        );
        assert_eq!(
            json!(plan.candidate_cursor),
            case["candidate_cursor"],
            "{case}"
        );
        assert_eq!(json!(plan.reconciliation), case["reconciliation"], "{case}");
    }
}

#[test]
fn pending_wrong_page_failure_or_oversize_never_emits_candidate() {
    assert!(matches!(
        CatchupState::begin(Mode::Personal, 0, &[Ordinal::ExactInt(1); 41]),
        Err(CatchupError::PageTooLarge)
    ));
    let first = [Ordinal::ExactInt(2); 35];
    let mut state = CatchupState::begin(Mode::Community, 1, &first).unwrap();
    let hint = state.next().unwrap().unwrap();
    assert_eq!(state.plan(), Err(CatchupError::Incomplete));
    assert_eq!(
        state.observe(hint, PageObservation::Unavailable),
        Err(CatchupError::Unavailable)
    );
    assert_eq!(state.plan(), Err(CatchupError::Failed));
    let mut state = CatchupState::begin(Mode::Community, 1, &first).unwrap();
    let hint = state.next().unwrap().unwrap();
    assert_eq!(
        state.observe(
            PageHint {
                offset: hint.offset + 1,
                count: 35
            },
            PageObservation::Ordinals(&[])
        ),
        Err(CatchupError::UnexpectedPage)
    );
    assert_eq!(state.plan(), Err(CatchupError::Failed));
}
