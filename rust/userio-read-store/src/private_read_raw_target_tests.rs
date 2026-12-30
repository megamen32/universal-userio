// Test-only include in private_read_http_tests.rs, reusing its existing
// ListFixtureGate/ListFixtureEffects and the exact shared old-Python fixture.
// This complements the direct decoded adapter and standalone parser tests:
// it exercises the full raw-target -> canonical request -> trusted gate ->
// real scoped store boundary, not a public endpoint or credential adapter.
#[test]
fn raw_target_preserves_once_decoded_scope_and_gate_order() {
    use crate::private_read_target::parse_read_target;

    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/private_read_http_list.json"
    ))
    .unwrap();
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/private_read_http_list.sql"))
        .unwrap();
    let store = ReadStore { connection };
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let original_cases = fixture["cases"].as_array().unwrap();
    let expected_body = |name| {
        let expected = &original_cases
            .iter()
            .find(|case| case["name"] == name)
            .unwrap()["python_response"];
        OwnerGetReply::Handled {
            status: expected["status"].as_u64().unwrap() as u16,
            body: expected["body"].clone(),
        }
    };

    // A blank ordinary source is ignored by the existing list parser, while
    // the encoded duplicate folder IDs deduplicate only after decoding.
    let same_pairs = [
        ("source", ""),
        ("source", " Telegram "),
        ("account_ref", "telegram:10"),
        ("conversation_ids", "same,same"),
    ];
    // The remaining percent syntax is literal data. A second decode would
    // incorrectly turn an unmatched account into the admitted local account.
    let double_encoded_pairs = [("source", "telegram"), ("account_ref", "telegram%3A10")];
    // Folder parsing keeps blank duplicates, unlike ordinary source handling.
    let duplicate_pairs = [("conversation_ids", "same"), ("conversation_ids", "")];

    let cases: [(&str, &[(&str, &str)], bool, OwnerGetReply, u32); 4] = [
        (
            "/v1/conversations?source=&source=%20Telegram%20&account_ref=telegram%3A10&conversation_ids=same%2Csame",
            &same_pairs,
            false,
            expected_body("same-account"),
            1,
        ),
        (
            "/v1/conversations?source=telegram&account_ref=telegram%253A10",
            &double_encoded_pairs,
            false,
            expected_body("foreign-account-empty"),
            1,
        ),
        (
            "/v1/conversations?conversation_ids=same&conversation_ids=",
            &duplicate_pairs,
            false,
            expected_body("invalid-folder-after-admission"),
            0,
        ),
        (
            "/v1/conversations?conversation_ids=same&conversation_ids=",
            &duplicate_pairs,
            true,
            expected_body("read-disabled-before-bad-query"),
            0,
        ),
    ];
    for (raw, expected_pairs, disabled, expected, effect_calls) in cases {
        let parsed = parse_read_target(raw).unwrap();
        assert_eq!(parsed.path, "/v1/conversations");
        let pairs = parsed.query_pairs();
        assert_eq!(pairs, expected_pairs, "{raw}");
        let gate = ListFixtureGate {
            owner: &owner,
            query: expected_pairs,
            disabled,
            calls: Cell::new(0),
        };
        let effects = ListFixtureEffects(Cell::new(0));
        let request = CanonicalReadRequest::from_parts("GET", parsed.path, &pairs).unwrap();
        let actual = serve_private_read(
            request,
            Some(&gate),
            Some(OwnerRouteDependencies {
                store: &store,
                list: &effects,
                phone: &effects,
            }),
            None,
        );
        assert_eq!(actual, expected, "{raw}; disabled={disabled}");
        assert_eq!(gate.calls.get(), 1, "{raw}");
        assert_eq!(effects.0.get(), effect_calls, "{raw}");
    }
}
