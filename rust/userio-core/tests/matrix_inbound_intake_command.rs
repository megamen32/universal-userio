use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn plan(input: Value) -> Value {
    execute_pure(&json!({"version":1,"request_id":"fixture",
        "operation":"matrix.plan_inbound_intake","input":input}))
}

#[test]
fn command_preserves_existing_projection_refusal_claim_and_shutdown() {
    for (eligibility, receipt, stopping, expected) in [
        ("eligible", false, false, "claim"),
        ("eligible", true, false, "project_previous"),
        ("expired", true, false, "project_previous"),
        ("expired", false, false, "refuse"),
        ("eligible", false, true, "stop"),
        ("expired", true, true, "stop"),
    ] {
        assert_eq!(
            plan(json!({"eligibility":eligibility,"receipt_present":receipt,"stopping":stopping})),
            json!({"version":1,"request_id":"fixture","ok":true,"result":{"action":expected}})
        );
    }
}

#[test]
fn command_cannot_invent_admission_or_accept_malformed_facts() {
    for input in [
        json!({"eligibility":"room_not_one_to_one","receipt_present":false,"stopping":false}),
        json!({"eligibility":"eligible","receipt_present":1,"stopping":false}),
        json!({"eligibility":"eligible","receipt_present":false,"stopping":null}),
        json!({"eligibility":"eligible","receipt_present":false,"stopping":false,"owner":"outside"}),
    ] {
        assert_eq!(
            plan(input),
            json!({"version":1,"request_id":"fixture","ok":false,
                                    "error":{"code":"invalid_request"}})
        );
    }
}

fn checkpoint(input: Value) -> Value {
    execute_pure(&json!({"version":1,"request_id":"fixture",
        "operation":"matrix.plan_inbound_checkpoint","input":input}))
}

#[test]
fn checkpoint_advances_only_a_settled_nonstopping_batch() {
    for (all_processed, stopping, expected) in [
        (true, false, true),
        (false, false, false),
        (true, true, false),
        (false, true, false),
    ] {
        assert_eq!(
            checkpoint(json!({"all_processed":all_processed,"stopping":stopping})),
            json!({"version":1,"request_id":"fixture","ok":true,"result":{"advance":expected}})
        );
    }
    for input in [
        json!({"all_processed":1,"stopping":false}),
        json!({"all_processed":true,"stopping":null}),
        json!({"all_processed":true,"stopping":false,"cursor":"opaque"}),
    ] {
        assert_eq!(
            checkpoint(input),
            json!({"version":1,"request_id":"fixture","ok":false,
                                    "error":{"code":"invalid_request"}})
        );
    }
}
