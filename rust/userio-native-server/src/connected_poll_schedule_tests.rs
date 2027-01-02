use super::*;
use serde_json::Value;

#[test]
fn actual_legacy_round_robin_reference_across_changing_snapshots() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/connected_poll_schedule.json"
    ))
    .unwrap();
    let mut cursor = ConnectedPollCursor::default();
    for case in fixture["steps"].as_array().unwrap() {
        let count = case["size"].as_u64().unwrap() as usize;
        let ordered: Vec<_> = (0..count).collect();
        let batch = cursor.next(&ordered);
        let got: Vec<_> = batch.selected.into_iter().copied().collect();
        let expected: Vec<_> = case["selected"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_u64().unwrap() as usize)
            .collect();
        assert_eq!(got, expected, "{case}");
        assert_eq!(cursor.position, case["cursor"].as_u64().unwrap() as usize);
        assert_eq!(
            batch.max_concurrent,
            fixture["max_concurrent"].as_u64().unwrap() as usize
        );
        assert_eq!(
            batch.wait_after_iteration.as_secs(),
            fixture["wait_seconds"].as_u64().unwrap()
        );
    }
}

#[test]
fn positional_cursor_advances_before_any_external_job_result() {
    let mut cursor = ConnectedPollCursor::default();
    let ordered: Vec<_> = (0..20).collect();
    let first = cursor.next(&ordered);
    assert_eq!(first.selected.len(), 16);
    // No job result supplied: next snapshot is a different ordering and
    // legacy uses positional resume, not remembered account identity.
    let later: Vec<_> = (100..120).collect();
    let second = cursor.next(&later);
    assert_eq!(
        second.selected.into_iter().copied().collect::<Vec<_>>(),
        (116..120).chain(100..112).collect::<Vec<_>>()
    );
    assert_eq!(cursor.position, 12);
}
