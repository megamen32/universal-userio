use userio_core::search_fuzzy_driver::{
    drive_scoped_fuzzy_candidates, FuzzyDriverCandidate, FuzzyDriverError, FuzzyDriverRequest,
    FuzzyDriverStop,
};

fn row(id: i64, text: &str) -> FuzzyDriverCandidate {
    FuzzyDriverCandidate {
        document_id: id,
        message_rowid: id + 1000,
        indexed_text: text.into(),
    }
}

#[test]
fn ordinary() {
    let mut rows: Vec<_> = (1..=250).map(|id| row(id, "unrelated")).collect();
    rows[0] = row(1, "alphanim");
    rows.extend([
        row(251, "alphanim"),
        row(252, "alphanun"),
        row(253, "alphanim"),
    ]);
    let mut requests = Vec::new();
    let page = drive_scoped_fuzzy_candidates(
        &["alphanum"],
        &[1001],
        1,
        2,
        |request| {
            requests.push(request);
            let start = request.offset.min(rows.len());
            let end = (start + request.limit).min(rows.len());
            Ok::<_, ()>(rows[start..end].to_vec())
        },
        || true,
    )
    .unwrap();
    assert_eq!(
        requests,
        [
            FuzzyDriverRequest {
                offset: 0,
                limit: 250
            },
            FuzzyDriverRequest {
                offset: 250,
                limit: 250
            }
        ]
    );
    assert_eq!(page.stop, FuzzyDriverStop::EnoughCandidates);
    assert_eq!(page.initial_budget, 8000);
    assert_eq!(page.remaining, 7747);
    assert_eq!(
        page.rows
            .iter()
            .map(|r| (r.document_id, r.message_rowid, r.distance, r.score))
            .collect::<Vec<_>>(),
        [(252, 1252, 1, 0.5), (251, 1251, 1, 0.5)]
    );
}

#[test]
fn negatives() {
    let mut called = false;
    let result = drive_scoped_fuzzy_candidates(
        &["alphanum"],
        &[],
        0,
        1,
        |_| {
            called = true;
            Ok::<_, &str>(vec![])
        },
        || false,
    );
    assert_eq!(result, Err(FuzzyDriverError::Deadline));
    assert!(!called);
    let mut clock = 0;
    let result = drive_scoped_fuzzy_candidates(
        &["alphanum"],
        &[],
        0,
        1,
        |_| Ok::<_, &str>(vec![row(1, "alphanim")]),
        || {
            clock += 1;
            clock == 1
        },
    );
    assert_eq!(result, Err(FuzzyDriverError::Deadline));
    // A terminal ranked batch cannot reopen a deadline after an expiry
    // observation, even if a faulty adapter later reports true again.
    let mut clock = 0;
    let result = drive_scoped_fuzzy_candidates(
        &["alphanum"],
        &[],
        0,
        1,
        |_| Ok::<_, ()>(vec![row(1, "alphanim")]),
        || {
            clock += 1;
            clock != 3
        },
    );
    assert_eq!(result, Err(FuzzyDriverError::Deadline));
    let result = drive_scoped_fuzzy_candidates(
        &["alphanum"],
        &[],
        0,
        1,
        |_| Err::<Vec<_>, _>("fixture read failure"),
        || true,
    );
    assert_eq!(result, Err(FuzzyDriverError::Read("fixture read failure")));
    let result = drive_scoped_fuzzy_candidates(
        &["alphanum"],
        &[],
        0,
        1,
        |_| Ok::<_, ()>((1..=251).map(|id| row(id, "unrelated")).collect()),
        || true,
    );
    assert_eq!(result, Err(FuzzyDriverError::InvalidReceipt));
    let result = drive_scoped_fuzzy_candidates(
        &["alphanum"],
        &[],
        0,
        1,
        |_| Ok::<_, ()>(vec![row(1, "unrelated"), row(1, "unrelated")]),
        || true,
    );
    assert_eq!(result, Err(FuzzyDriverError::RankRejected));
    let result = drive_scoped_fuzzy_candidates(
        &["alpha"],
        &[],
        0,
        1,
        |_| -> Result<Vec<_>, ()> { panic!("unindexed must refuse before read") },
        || true,
    );
    assert_eq!(result, Err(FuzzyDriverError::RankRejected));
}
