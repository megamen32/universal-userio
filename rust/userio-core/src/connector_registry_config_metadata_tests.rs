use super::*;
use serde_json::{json, Value};

#[test]
fn exact_legacy_config_structural_reference() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/connector_registry_config_metadata.json"
    ))
    .unwrap();
    for case in cases {
        let local: Vec<&str> = case["declared"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let got=match plan(&case["entries"],&local) {
            Ok(groups)=>json!(groups.into_iter().map(|group|json!({
                "owner":group.owner_ref,"account":group.account_ref,
                "entries":group.entries.into_iter().map(|e|json!({
                    "slot":e.input_slot,
                    "kind":match e.kind {
                        EntryKind::HttpShapeRequiresConstructorValidation=>json!({"http_shape":true}),
                        EntryKind::LocalShapeRequiresFactory{declared_adapter}=>json!({"local_shape":declared_adapter}),
                    },
                    "max_bytes":e.limits.max_bytes,"max_index":e.limits.max_index
                })).collect::<Vec<_>>()
            })).collect::<Vec<_>>()),
            Err(e)=>json!({"error":match e {
                ConfigError::InvalidConfiguration=>"invalid connector configuration",
                ConfigError::InvalidHttpDownloadPolicy=>"invalid_http_download_policy",
                ConfigError::MissingUserId=>"missing_user_id",
                ConfigError::MissingAccountRef=>"missing_account_ref",
            }}),
        };
        assert_eq!(got, case["expected"], "{case}");
    }
}
