use super::*;
fn candidate(row: &str, score: f64) -> UntrustedQdrantCandidate {
    UntrustedQdrantCandidate {
        message_rowid: row.into(),
        score,
        conversation_id: "fictional-conversation".into(),
        message_id: "fictional-message".into(),
        body_sha256: String::new(),
    }
}

#[test]
fn exact_seen_only_before_offset_no_refill_after_current_row_recheck() {
    let candidates = [
        candidate("10", 0.9),
        candidate("20", 0.8),
        candidate("30", 0.7),
        candidate("40", 0.6),
        candidate("50", 0.5),
    ];
    // Exact 10 excluded. Fuzzy 20 is NOT put in seen. Offset discards 20.
    // If later candidate 30 is refused, 50 must not refill the page.
    assert_eq!(
        pending_candidate_positions(&candidates, &[10], 1, 2).unwrap(),
        [2, 3]
    );
    assert!(pending_candidate_positions(&candidates, &[], i64::MAX, 1)
        .unwrap()
        .is_empty());
    assert!(pending_candidate_positions(&candidates, &[], -1, 1).is_err());
}

#[test]
fn exact_then_semantic_then_fuzzy_stable_ties_and_mode_before_truncation() {
    let rows = [
        RankObservation {
            kind: Kind::Exact,
            score: 1.0,
        },
        RankObservation {
            kind: Kind::Fuzzy,
            score: 0.9,
        },
        RankObservation {
            kind: Kind::Semantic,
            score: 0.4,
        },
        RankObservation {
            kind: Kind::Semantic,
            score: 0.8,
        },
        RankObservation {
            kind: Kind::Semantic,
            score: 0.8,
        },
    ];
    let preview = rank_preview(SemanticMessageMode::Hybrid, true, &rows, 3).unwrap();
    assert_eq!(preview.positions, [0, 3, 4]);
    assert_eq!(preview.mode_used, ModeUsed::Hybrid);
    // Visible page contains only exact, but selected set has semantic.
    let preview = rank_preview(SemanticMessageMode::Hybrid, true, &rows, 1).unwrap();
    assert_eq!(preview.positions, [0]);
    assert_eq!(preview.mode_used, ModeUsed::Hybrid);
    let preview = rank_preview(SemanticMessageMode::Semantic, false, &[], 1).unwrap();
    assert!(preview.positions.is_empty());
    assert_eq!(preview.mode_used, ModeUsed::Text);
    let invalid = [RankObservation {
        kind: Kind::Semantic,
        score: f64::NAN,
    }];
    assert!(rank_preview(SemanticMessageMode::Semantic, true, &invalid, 1).is_err());
}
