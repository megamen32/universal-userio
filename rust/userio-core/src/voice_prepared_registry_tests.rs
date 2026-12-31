use super::*;

fn metadata(created: f64, peer: &str, session: &str) -> PreparedCallMetadata {
    PreparedCallMetadata {
        created_at: created,
        peer: PreparedPeer {
            account_ref: "fixture-account".into(),
            peer_ref: peer.into(),
            peer_label: "fixture-label".into(),
        },
        route: PreparedRoute {
            session_id: Some(session.into()),
            session_harness: Some("codex".into()),
            call_mode: Some("incoming".into()),
            voice_transport: None,
            voice_target: None,
            host_answered_incoming: true,
            matrix_inbound_transport: false,
            context_fingerprint: "a".repeat(64),
        },
    }
}

#[test]
fn exact_ttl_and_single_consume_across_actual_generated_ids() {
    let mut registry = PreparedCallRegistry::new();
    let first = "11111111-2222-4333-8444-555555555555";
    let second = "aaaaaaaa-bbbb-5ccc-8ddd-eeeeeeeeeeee";
    registry
        .put(first.into(), metadata(1000., "first", "session"), vec![1])
        .unwrap();
    registry
        .put(second.into(), metadata(1000., "second", "session"), vec![2])
        .unwrap();
    assert_eq!(registry.len(), 2);
    assert_eq!(registry.prune(1300.), Ok(0));
    assert_eq!(
        registry.get(first).map(|entry| &entry.payload),
        Some(&vec![1])
    );
    assert_eq!(
        registry.pop(first).map(|entry| entry.payload),
        Some(vec![1])
    );
    assert!(registry.pop(first).is_none());
    assert!(!registry.contains(first));
    assert_eq!(registry.prune(1300.01), Ok(1));
    assert!(registry.get(second).is_none());
}

#[test]
fn existing_peer_refinement_never_replaces_route_or_refreshes_creation() {
    let mut registry = PreparedCallRegistry::new();
    let key = "11111111-2222-4333-8444-555555555555";
    registry
        .put(key.into(), metadata(1000., "old", "session"), "old")
        .unwrap();
    registry
        .put(key.into(), metadata(1000., "matrix", "session"), "matrix")
        .unwrap();
    registry
        .put(
            key.into(),
            metadata(1000., "telegram", "session"),
            "telegram",
        )
        .unwrap();
    assert_eq!(
        registry.get(key).map(|entry| &entry.payload),
        Some(&"telegram")
    );
    let peer = &registry.get(key).unwrap().metadata.peer;
    assert_eq!(
        (
            peer.account_ref.as_str(),
            peer.peer_ref.as_str(),
            peer.peer_label.as_str()
        ),
        ("fixture-account", "telegram", "fixture-label")
    );
    assert_eq!(
        registry.put(key.into(), metadata(1001., "other", "session"), "invalid"),
        Err(PreparedRegistryError::ChangedBinding)
    );
    assert_eq!(
        registry.put(key.into(), metadata(1000., "other", "foreign"), "invalid"),
        Err(PreparedRegistryError::ChangedBinding)
    );
    let mut route = metadata(1000., "other", "session");
    route.route.host_answered_incoming = false;
    assert_eq!(
        registry.put(key.into(), route, "invalid"),
        Err(PreparedRegistryError::ChangedBinding)
    );
    let mut changed_context = metadata(1000., "other", "session");
    changed_context.route.context_fingerprint = "b".repeat(64);
    assert_eq!(
        registry.put(key.into(), changed_context, "invalid"),
        Err(PreparedRegistryError::ChangedBinding)
    );
    assert_eq!(
        registry.get(key).map(|entry| &entry.payload),
        Some(&"telegram")
    );
    assert_eq!(
        registry.prune(f64::NAN),
        Err(PreparedRegistryError::InvalidClock)
    );
    assert_eq!(
        registry.get(key).map(|entry| &entry.payload),
        Some(&"telegram")
    );
    assert_eq!(
        registry.put("bad-key".into(), metadata(1000., "peer", "session"), "bad"),
        Err(PreparedRegistryError::InvalidCallId)
    );
    assert_eq!(registry.len(), 1);
}


#[test]
fn origin_receipt_requires_actual_consumption_and_exact_poll_budget() {
    let mut registry = PreparedCallRegistry::new();
    let first = "11111111-2222-4333-8444-555555555555";
    let second = "aaaaaaaa-bbbb-5ccc-8ddd-eeeeeeeeeeee";
    registry.put(first.into(),metadata(1000.,"first","session"),1).unwrap();
    registry.put(second.into(),metadata(1000.,"second","session"),2).unwrap();
    registry.begin_origin(first).unwrap();
    assert!(registry.begin_origin(first).is_err());
    assert_eq!(registry.poll_origin(first),Ok(OriginPoll::Waiting));
    assert!(registry.consume(second).is_some());
    assert_eq!(registry.poll_origin(first),Ok(OriginPoll::Waiting));
    assert!(registry.pop(first).is_some());
    assert_eq!(registry.poll_origin(first),Ok(OriginPoll::Failed));
    assert!(registry.put(first.into(),metadata(1000.,"first","session"),1).is_err());
    registry.end_origin(first).unwrap();
    registry.put(first.into(),metadata(1000.,"first","session"),1).unwrap();
    registry.begin_origin(first).unwrap();
    for _ in 0..70 {
        assert_eq!(registry.poll_origin(first),Ok(OriginPoll::Waiting));
    }
    assert!(registry.consume(first).is_some());
    assert!(registry.consume(first).is_none());
    assert_eq!(registry.poll_origin(first),Ok(OriginPoll::Consumed));
    registry.end_origin(first).unwrap();
    assert!(registry.poll_origin(first).is_err());
}

#[test]
fn origin_prune_and_timeout_never_prove_attachment() {
    let key="11111111-2222-4333-8444-555555555555";
    let mut registry=PreparedCallRegistry::new();
    registry.put(key.into(),metadata(1000.,"peer","session"),1).unwrap();
    registry.begin_origin(key).unwrap();
    registry.prune(1301.).unwrap();
    assert_eq!(registry.poll_origin(key),Ok(OriginPoll::Failed));
    registry.end_origin(key).unwrap();
    registry.put(key.into(),metadata(1000.,"peer","session"),1).unwrap();
    registry.begin_origin(key).unwrap();
    for _ in 0..70 {
        assert_eq!(registry.poll_origin(key),Ok(OriginPoll::Waiting));
    }
    assert_eq!(registry.poll_origin(key),Ok(OriginPoll::Failed));
    assert!(registry.consume(key).is_some());
    assert_eq!(registry.poll_origin(key),Ok(OriginPoll::Failed));
    registry.end_origin(key).unwrap();
}
