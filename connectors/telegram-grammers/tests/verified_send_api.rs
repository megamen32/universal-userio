use userio_telegram_grammers::native::RunningClient;

// The verified runner must expose only the scoped, session-bound operation.
fn verified_send_is_available(owner: &RunningClient) {
    let _future = owner.draft_stored(std::path::Path::new("unused"), "user", "account", "chat", "text", 1, serde_json::Value::Null);
}

#[test]
fn verified_runner_exposes_scoped_draft_operation() {
    let _ = verified_send_is_available;
}
