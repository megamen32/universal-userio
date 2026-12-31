use super::*;

fn counts<'a>(scope: &'a [&'a str]) -> ScopedStatusCounts<'a> {
    ScopedStatusCounts {
        owner: "fictional-owner",
        fingerprint: "fictional-fingerprint",
        scope,
        live: 3,
        indexed: 2,
        chunks: 7,
        pending: 1,
        errors: 0,
        partial: 0,
    }
}
fn frontier() -> OwnerStatusFrontier<'static> {
    OwnerStatusFrontier {
        owner: "fictional-owner",
        fingerprint: "fictional-fingerprint",
        checkpoint: Some(81),
        max_rowid: 300,
    }
}
fn project<'a>(
    scope: &'a [&'a str],
    c: ScopedStatusCounts<'a>,
    f: OwnerStatusFrontier<'_>,
) -> SemanticStatusProjection {
    project_status(
        "fictional-owner",
        "fictional-fingerprint",
        scope,
        Some(c),
        Some(f),
    )
    .unwrap()
}

#[test]
fn scoped_status_keeps_global_frontier_and_duplicate_scope() {
    let scope = ["fictional-chat", "fictional-chat"];
    let result = project(&scope, counts(&scope), frontier());
    assert_eq!(
        result,
        SemanticStatusProjection {
            checkpoint: 81,
            max_rowid: 300,
            live_messages: 3,
            indexed_messages: 2,
            indexed_chunks: 7,
            pending: 1,
            errors: 0,
            partial: 0,
            scope_conversations: 2,
            coverage_ratio: 0.6667,
            legacy_complete: false
        }
    );
}

#[test]
fn legacy_status_is_not_clamped_and_never_complete_for_empty() {
    let mut c = counts(&[]);
    let mut f = frontier();
    f.checkpoint = None;
    c.pending = 0;
    c.indexed = 4;
    assert!(project(&[], c, f).legacy_complete);
    assert_eq!(project(&[], c, f).coverage_ratio, 1.3333);
    assert_eq!(project(&[], c, f).checkpoint, 0);
    c.errors = 1;
    assert!(!project(&[], c, f).legacy_complete);
    c.errors = 0;
    c.partial = 1;
    assert!(!project(&[], c, f).legacy_complete);
    c.partial = 0;
    c.live = 0;
    assert_eq!(project(&[], c, f).coverage_ratio, 0.0);
    assert!(!project(&[], c, f).legacy_complete);
}

#[test]
fn exact_python_rounding_of_integer_ratio() {
    assert_eq!(legacy_ratio(1, 32), 0.0312);
    assert_eq!(legacy_ratio(3, 32), 0.0938);
    assert_eq!(legacy_ratio(1, 20_000), 0.0001);
    assert_eq!(legacy_ratio(3, 20_000), 0.0001);
    assert_eq!(legacy_ratio(i64::MAX, 1), 9_223_372_036_854_776_000.0);
    assert_eq!(legacy_ratio(1, i64::MAX), 0.0);
}

#[test]
fn rejects_missing_foreign_or_inconsistent_facts() {
    let c = counts(&[]);
    let f = frontier();
    let check = |c, f| project_status("fictional-owner", "fictional-fingerprint", &[], c, f);
    assert!(check(None, Some(f)).is_err());
    assert!(check(Some(c), None).is_err());
    assert!(check(
        Some(ScopedStatusCounts {
            owner: "foreign",
            ..c
        }),
        Some(f)
    )
    .is_err());
    assert!(check(
        Some(c),
        Some(OwnerStatusFrontier {
            fingerprint: "foreign",
            ..f
        })
    )
    .is_err());
    assert!(check(
        Some(ScopedStatusCounts {
            scope: &["wrong-chat"],
            ..c
        }),
        Some(f)
    )
    .is_err());
    assert!(check(Some(ScopedStatusCounts { pending: -1, ..c }), Some(f)).is_err());
}
