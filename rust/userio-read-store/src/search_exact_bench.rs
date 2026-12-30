//! Test-only process entry for the hosted synthetic exact text path benchmark.
//! The existing private search method remains private; no runtime listener,
//! external data path or identity input. Register only under cfg(test).

use crate::{
    search_exact_composition::ExactSearchError, search_exact_page::ExactTextScope, AdmittedOwner,
    ReadStore,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::time::Instant;

fn text<'a>(case: &'a Value, key: &str) -> &'a str {
    case[key].as_str().expect("fixed fixture text")
}

#[test]
#[ignore = "explicit hosted synthetic benchmark; no production data"]
fn hosted_exact_text_search_process() {
    let workload = std::env::var("USERIO_SEARCH_BENCH_WORKLOAD").expect("fixed benchmark workload");
    let repeat = match std::env::var("USERIO_SEARCH_BENCH_REPEAT").as_deref() {
        Ok("1") => 1,
        Ok("7") => 7,
        _ => panic!("benchmark repeat must be 1 or 7"),
    };
    let measure = match std::env::var("USERIO_SEARCH_BENCH_MEASURE").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        _ => panic!("explicit benchmark measurement mode required"),
    };
    let setup_start = measure.then(Instant::now);
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/search_exact_composition.sql"
    ))
    .unwrap();
    let cases: Value = match workload.as_str() {
        "reference" | "reference-differences" => Value::Array([
            include_str!("../tests/fixtures/search_exact_composition.json"),
            include_str!("../tests/fixtures/search_exact_composition_filters.json"),
        ]
        .into_iter()
        .flat_map(|fixture| serde_json::from_str::<Vec<Value>>(fixture).unwrap())
        .collect()),
        "scaled" => {
            db.execute_batch(include_str!(
                "../tests/fixtures/search_exact_bench_scale.sql"
            ))
            .unwrap();
            serde_json::from_str(include_str!(
                "../tests/fixtures/search_exact_bench_cases.json"
            ))
            .unwrap()
        }
        _ => panic!("unknown benchmark workload"),
    };
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    let store = ReadStore { connection: db };
    let setup_ns_diagnostic = setup_start.map(|start| start.elapsed().as_nanos());
    let supported: Vec<_> = cases
        .as_array()
        .unwrap()
        .iter()
        .filter(|case| {
            let comparable = case["native_error"].is_null()
                && case["expected_native"] == case["expected_python"];
            match workload.as_str() {
                "reference" => comparable,
                "reference-differences" => !comparable,
                "scaled" => true,
                _ => unreachable!(),
            }
        })
        .collect();
    if workload == "reference-differences" {
        assert_eq!(repeat, 1);
        assert!(!measure, "non-comparable cases are never timed");
    }
    assert!(!supported.is_empty());
    let mut search_ns = 0u128;
    let mut first: Option<Vec<Value>> = None;
    for _ in 0..repeat {
        let mut results = Vec::new();
        for case in &supported {
            // The synthetic, compiled fixture supplies this test-only owner.
            let owner = AdmittedOwner::from_admission(text(case, "owner")).unwrap();
            let ids = case["conversation_ids"].as_array().map(|ids| {
                ids.iter()
                    .map(|id| id.as_str().unwrap())
                    .collect::<Vec<_>>()
            });
            let start = measure.then(Instant::now);
            let outcome = store.exact_search_text_page(
                &owner,
                ExactTextScope {
                    source: case["source"].as_str(),
                    account_ref: case["account_ref"].as_str(),
                    conversation_ids: ids.as_deref(),
                },
                text(case, "query"),
                case["limit"].as_i64().unwrap(),
                case["offset"].as_i64().unwrap(),
                text(case, "base_url"),
            );
            if let Some(start) = start {
                search_ns += start.elapsed().as_nanos();
            }
            if let Some(error) = case["native_error"].as_str() {
                assert_eq!(workload, "reference-differences");
                assert!(
                    matches!(outcome,Err(ExactSearchError::Projection(actual)) if actual == error)
                );
                results.push(json!({"name":case["name"],"error":error}));
                continue;
            }
            let rows = outcome.expect("actual private native path required");
            if let Some(expected) = case["expected_native"].as_array() {
                assert_eq!(&rows, expected, "fixed synthetic reference parity");
            }
            if let Some(count) = case["expected_count"].as_u64() {
                assert_eq!(rows.len(), count as usize, "synthetic scale result count");
            }
            results.push(json!({"name":case["name"],"rows":rows}));
        }
        if let Some(expected) = &first {
            assert_eq!(
                expected, &results,
                "repeated exact results must be identical"
            );
        } else {
            first = Some(results);
        }
    }
    println!(
        "USERIO_SEARCH_BENCH_JSON={}",
        json!({
            "workload":workload,"repeat":repeat,"queries":repeat*supported.len(),
            "setup_ns_diagnostic":setup_ns_diagnostic,"search_ns":measure.then_some(search_ns),"sqlite":rusqlite::version(),
            "results":first.expect("at least one measured pass"),
        })
    );
}
