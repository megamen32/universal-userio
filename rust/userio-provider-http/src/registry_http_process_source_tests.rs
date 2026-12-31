use super::*;
use serde_json::{json, Value};

#[test]
fn exact_legacy_fixed_process_key_default_and_shape() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/registry_http_process_source.json"
    ))
    .unwrap();
    for case in cases {
        let mut names = Vec::new();
        let declared: Vec<&str> = case["declared"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let result = select_process(
            |name| {
                names.push(name.to_owned());
                Ok(case["raw"].as_str().map(OsString::from))
            },
            &declared,
        );
        assert_eq!(names, [CONFIG_NAME]);
        match case["error"].as_str() {
            Some("json") => assert!(matches!(result, Err(SelectionError::InvalidJson))),
            Some("shape") => assert!(matches!(result, Err(SelectionError::InvalidShape))),
            None => {
                let selected = result.ok().expect("fictional shape");
                assert_eq!(*selected.fixture_entries(), case["parsed"]);
                assert!(matches!(
                    selected.retain_http_entry(None),
                    Err(SelectionError::MissingBinding)
                ));
            }
            _ => panic!("unsupported fixture"),
        }
    }
}

#[test]
fn exact_same_snapshot_owner_account_and_entry_required() {
    let rows = json!([
        {"user_id":"fictional-owner","account_ref":"fictional-account","url":"first-endpoint","token_file":"first-ref"},
        {"user_id":"fictional-owner","account_ref":"fictional-account","url":"second-endpoint","token_file":"second-ref",
         "http_download_max_bytes":31,"http_download_max_index":2},
        {"user_id":"other","account_ref":"fictional-account","url":"other-endpoint","token_file":"other-ref"},
        {"user_id":"fictional-owner","account_ref":"fictional-account","adapter":"fixture"}
    ]);
    let raw = rows.to_string();
    let select = || {
        select_process(|_| Ok(Some(OsString::from(raw.as_str()))), &["fixture"])
            .ok()
            .unwrap()
    };
    let first = select();
    let other = select();
    fn witness<'a>(
        selected: &'a SelectedRegistryProcessConfig,
        owner_ref: &'a str,
        account_ref: &'a str,
        entry_slot: usize,
    ) -> CurrentOwnerAccountEntry<'a> {
        CurrentOwnerAccountEntry {
            selected,
            owner_ref,
            account_ref,
            entry_slot,
        }
    }
    let w = witness(&first, "fictional-owner", "fictional-account", 1);
    let retained = first.retain_http_entry(Some(&w)).ok().unwrap();
    assert_eq!(retained.endpoint, "second-endpoint");
    assert_eq!(retained.token_file, "second-ref");
    assert_eq!(
        (retained.entry_slot, retained.max_bytes, retained.max_index),
        (1, 31, 2)
    );
    assert!(matches!(
        other.retain_http_entry(Some(&w)),
        Err(SelectionError::ScopeMismatch)
    ));
    assert!(matches!(
        first.retain_http_entry(Some(&witness(
            &first,
            "fictional-owner",
            "fictional-account",
            2
        ))),
        Err(SelectionError::ScopeMismatch)
    ));
    assert!(matches!(
        first.retain_http_entry(Some(&witness(&first, "fictional-owner", "unknown", 1))),
        Err(SelectionError::ScopeMismatch)
    ));
    assert!(matches!(
        first.retain_http_entry(Some(&witness(
            &first,
            "fictional-owner",
            "fictional-account",
            3
        ))),
        Err(SelectionError::NotHttpEntry)
    ));
    assert!(matches!(
        first.retain_http_entry(Some(&witness(
            &first,
            "fictional-owner",
            "fictional-account",
            4
        ))),
        Err(SelectionError::EntryMissing)
    ));
}

#[test]
fn unavailable_or_invalid_source_is_not_default_empty() {
    match select_process(|_| Err(SelectionError::SourceUnavailable), &[]) {
        Err(SelectionError::SourceUnavailable) => (),
        _ => panic!("source failure was lost"),
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        assert!(matches!(
            select_process(|_| Ok(Some(OsString::from_vec(vec![0xff]))), &[]),
            Err(SelectionError::InvalidText)
        ));
    }
}
