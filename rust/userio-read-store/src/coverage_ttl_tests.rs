use super::*;
fn text(owner: &str, fp: &str) -> CoverageKey {
    CoverageKey::Text {
        owner: owner.into(),
        fingerprint: Some(fp.into()),
    }
}
fn semantic(owner: &str, fp: &str, scope: &[&str]) -> CoverageKey {
    CoverageKey::Semantic {
        owner: owner.into(),
        fingerprint: fp.into(),
        scope: (!scope.is_empty()).then(|| scope.iter().map(|v| (*v).to_owned()).collect()),
    }
}

#[test]
fn exact_legacy_kind_scope_order_duplicates_and_ttl() {
    let at = Instant::now();
    let mut cache = TimedCoverageMap::<u64>::default();
    cache.publish(text("fictional-owner", "fp"), 1, at);
    cache.publish(
        semantic("fictional-owner", "fp", &[]),
        2,
        at + Duration::from_secs(1),
    );
    cache.publish(
        semantic("fictional-owner", "fp", &["a", "b", "a"]),
        3,
        at + Duration::from_secs(2),
    );
    assert_eq!(
        cache
            .lookup(
                &text("fictional-owner", "fp"),
                at + Duration::from_millis(29_999)
            )
            .unwrap(),
        Some((1, 29))
    );
    assert_eq!(
        cache
            .lookup(
                &semantic("fictional-owner", "fp", &["a", "b", "a"]),
                at + Duration::from_millis(29_999)
            )
            .unwrap(),
        Some((3, 27))
    );
    for key in [
        text("fictional-other", "fp"),
        text("fictional-owner", "changed"),
        semantic("fictional-owner", "fp", &["a", "a", "b"]),
        semantic("fictional-owner", "fp", &["a", "b"]),
        semantic("fictional-other", "fp", &[]),
    ] {
        assert_eq!(
            cache.lookup(&key, at + Duration::from_secs(3)).unwrap(),
            None
        );
    }
    assert_eq!(
        cache
            .lookup(&text("fictional-owner", "fp"), at + TTL)
            .unwrap(),
        None
    );
    cache.sweep(at + TTL);
    assert_eq!(cache.len(), 2);
    assert_eq!(
        cache
            .lookup(&semantic("fictional-owner", "fp", &[]), at + TTL)
            .unwrap(),
        Some((2, 29))
    );
    cache.sweep(at + TTL + Duration::from_secs(2));
    assert!(cache.is_empty());
}

#[test]
fn backward_clock_refuses_and_failed_count_never_publishes() {
    let at = Instant::now();
    let mut cache = TimedCoverageMap::<u64>::default();
    assert!(cache.is_empty());
    let key = text("fictional-owner", "fp");
    assert_eq!(cache.lookup(&key, at).unwrap(), None);
    cache.sweep(at); // A count error produces no publish.
    assert!(cache.is_empty());
    cache.publish(text("fictional-owner", "fp"), 7, at);
    assert_eq!(
        cache.lookup(&key, at - Duration::from_millis(1)),
        Err(InvalidClock)
    );
    assert_eq!(
        cache.lookup(&key, at + Duration::from_millis(999)).unwrap(),
        Some((7, 0))
    );
}
