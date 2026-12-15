use std::process::Command;
use userio_telegram_grammers::native::{OwnershipGuard, PreparedClient};

fn js_attempt(dir: &std::path::Path) -> bool {
    Command::new("node").arg("tests/ownership_process.mjs").arg(dir).args(["account","telegram:123","2a"])
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).status().unwrap().success()
}

#[tokio::test(flavor = "current_thread")]
async fn js_cannot_own_while_rust_pool_runs() {
    let root = tempfile::tempdir().unwrap();
    let profile = opentele2_core::api::ApiProfile { api_id:1, api_hash:"synthetic".into(), device_model:"test".into(), system_version:"test".into(), app_version:"test".into(), lang_code:"en".into(), system_lang_code:"en".into(), lang_pack:String::new() };
    let guard = OwnershipGuard::live(root.path(),"telegram:123",&[42u8;256]).unwrap();
    let runner = PreparedClient::own_application(&profile,guard).unwrap().start();
    assert!(!js_attempt(root.path()));
    runner.shutdown().await.unwrap();
    assert!(js_attempt(root.path()));
}
