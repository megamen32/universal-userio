use super::*;
use serde_json::{json, Value};

#[test]
fn actual_legacy_selection_reference() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/voice_runtime_selection.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let input = &case["environment"];
        let plan = voice_runtime_plan(&ExplicitSelection {
            matrix_inbound_accounts: input["USERIO_MATRIX_INBOUND_ACCOUNTS"].as_str(),
            question_phone_enabled: input["USERIO_QUESTION_PHONE_ENABLED"].as_str(),
            telemost_local: input["USERIO_TELEMOST_LOCAL"].as_str(),
            telemost_ssh_host: input["USERIO_TELEMOST_SSH_HOST"].as_str(),
        });
        assert_eq!(
            json!({"matrix_inbound":plan.matrix_inbound,"question_phone":plan.question_phone,"telemost_recorder":plan.telemost_recorder}),
            case["expected"],
            "{case}"
        );
        let mode = recorder_mode(
            input["USERIO_TELEMOST_LOCAL"].as_str(),
            input["USERIO_TELEMOST_SSH_HOST"].as_str(),
        );
        let label = mode.map(|value| match value {
            RecorderMode::Local => "local",
            RecorderMode::Ssh => "ssh",
        });
        assert_eq!(label, case["recorder_mode"].as_str(), "{case}");
    }
}
