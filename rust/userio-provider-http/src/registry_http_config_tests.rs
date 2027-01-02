use super::*;
use serde_json::{json, Value};

fn facts<'a>(input: &'a OpaqueRegistryConfig<'a>) -> ConfigFacts<'a> {
    ConfigFacts {
        input,
        owner: Evidence::Matching,
        account: Evidence::Matching,
        entry: Evidence::Matching,
        limits: Evidence::Matching,
    }
}
#[test]
fn exact_ordinary_legacy_constructor_and_read_limits_reference() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../tests/fixtures/registry_http_config.json")).unwrap();
    for case in cases {
        let input = OpaqueRegistryConfig {
            owner_ref: "fictional-owner",
            account_ref: "fictional-account",
            entry_slot: 0,
            endpoint: case["endpoint"].as_str().unwrap(),
            token_file: case["token_file"].as_str().unwrap(),
            max_bytes: case["max_bytes"].as_u64().unwrap(),
            max_index: case["max_index"].as_u64().unwrap(),
        };
        let got = match check(&input, &facts(&input)) {
            Err(e) => json!({"error":match e{
                ConfigError::InvalidEndpoint=>"endpoint",
                ConfigError::MissingTokenFile=>"token_file",
                ConfigError::InvalidLimits=>"limits",
                _=>panic!("unexpected {e:?}"),
            }}),
            Ok(config) => {
                let operation = match case["operation"].as_str().unwrap() {
                    "capabilities" => FixedRead::Capabilities,
                    "history_page" => FixedRead::HistoryPage,
                    "download" => FixedRead::Download {
                        attachment_index: &case["index"],
                    },
                    _ => panic!("unsupported fixture"),
                };
                match config.read_shape(operation) {
                    Err(ConfigError::InvalidAttachmentIndex) => json!({"error":"index"}),
                    Err(e) => panic!("unexpected {e:?}"),
                    Ok(shape) => {
                        json!({"base":config._base_endpoint,"path":shape.path,"operation":shape.operation,
                        "timeout":shape.timeout_seconds,"response_bytes":shape.response_bytes,
                        "download_max_bytes":shape.download_max_bytes,"index":shape.attachment_index})
                    }
                }
            }
        };
        assert_eq!(got, case["expected"], "{case}");
    }
}
#[test]
fn ambiguous_endpoints_and_foreign_config_evidence_never_shape_read() {
    let input = OpaqueRegistryConfig {
        owner_ref: "fictional-owner",
        account_ref: "fictional-account",
        entry_slot: 0,
        endpoint: "https://fixture.invalid/path/",
        token_file: "fictional-ref",
        max_bytes: DEFAULT_HTTP_BYTES,
        max_index: 99,
    };
    let other = OpaqueRegistryConfig { ..input };
    assert!(matches!(
        check(&input, &facts(&other)),
        Err(ConfigError::ScopeRefused)
    ));
    assert!(matches!(
        check(
            &input,
            &ConfigFacts {
                entry: Evidence::Unavailable,
                ..facts(&input)
            }
        ),
        Err(ConfigError::ScopeUnavailable)
    ));
    for endpoint in [
        "http:fixture.invalid",
        "http:///fixture.invalid",
        "http://@fixture.invalid",
        "http://fixture.invalid?",
        "http://fixture.invalid#",
        "https://fixture.invalid/has space",
        "http://fixture.invalid\\path",
    ] {
        let invalid = OpaqueRegistryConfig { endpoint, ..input };
        assert!(matches!(
            check(&invalid, &facts(&invalid)),
            Err(ConfigError::InvalidEndpoint)
        ));
    }
}
