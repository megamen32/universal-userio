//! Test-only pure model of the complete, already-scoped candidate sets from
//! one logical snapshot. This is intentionally not a runtime merger. A real
//! implementation must UNION document identities in one SQL snapshot before
//! applying ORDER/LIMIT/OFFSET, rather than independently paging each arm.
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Key {
    document_id: i64,
    received_at: Option<f64>,
}

// Contract oracle only. Inputs are complete fictional sets, never arbitrary
// paged streams or untrusted live row evidence.
fn union_then_page(
    body: &[Key],
    attachment: &[Key],
    limit: usize,
    offset: usize,
) -> Result<Vec<i64>, &'static str> {
    if !(1..=200).contains(&limit) {
        return Err("invalid page");
    }
    let mut by_document = BTreeMap::new();
    for &candidate in body.iter().chain(attachment) {
        if candidate
            .received_at
            .is_some_and(|timestamp| !timestamp.is_finite())
        {
            return Err("invalid timestamp");
        }
        if let Some(previous) = by_document.insert(candidate.document_id, candidate.received_at) {
            if previous != candidate.received_at {
                return Err("inconsistent snapshot identity");
            }
        }
    }
    let mut sorted: Vec<_> = by_document.into_iter().collect();
    sorted.sort_by(|(left_id, left_time), (right_id, right_time)| {
        // SQLite DESC places NULL last; equal numeric timestamps use ID DESC.
        let time_order = match (right_time, left_time) {
            (Some(r), Some(l)) => r.partial_cmp(l).unwrap(),
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (None, None) => std::cmp::Ordering::Equal,
        };
        time_order.then_with(|| right_id.cmp(left_id))
    });
    Ok(sorted
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(id, _)| id)
        .collect())
}

#[test]
fn complete_mixed_sets_use_one_deduplicated_global_page() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/search_exact_union.json")).unwrap();
    let keys = |value: &serde_json::Value| -> Vec<Key> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|r| Key {
                document_id: r[0].as_i64().unwrap(),
                received_at: r[1].as_f64(),
            })
            .collect()
    };
    for bucket in fixture["buckets"].as_array().unwrap() {
        let body = keys(&bucket["body"]);
        let attachment = keys(&bucket["attachment"]);
        for page in bucket["pages"].as_array().unwrap() {
            let got = union_then_page(
                &body,
                &attachment,
                page["limit"].as_u64().unwrap() as usize,
                page["offset"].as_u64().unwrap() as usize,
            )
            .unwrap();
            assert_eq!(
                serde_json::json!(got),
                page["expected"],
                "{}",
                bucket["name"]
            );
        }
    }
}

#[test]
fn inconsistent_keys_do_not_choose_a_preferred_arm() {
    let a = Key {
        document_id: 1,
        received_at: None,
    };
    let b = Key {
        document_id: 1,
        received_at: Some(1.0),
    };
    assert!(union_then_page(&[a], &[b], 1, 0).is_err());
    assert!(union_then_page(&[a], &[a], 0, 0).is_err());
}
