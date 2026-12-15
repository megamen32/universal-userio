mod fixtures;
mod normalize;

#[test]
fn synthetic_parser() {
    assert_eq!(fixtures::message(), "Synthetic message");
    let poll = normalize::media(&fixtures::poll());
    assert_eq!(poll["question"], "Synthetic question?");
    assert_eq!(poll["options"][0]["votes"], 3);
    assert_eq!(poll["total_voters"], 4);
    let document = normalize::media(&fixtures::document());
    assert_eq!(document["filename"], "synthetic.txt");
}

#[tokio::test(flavor = "current_thread")]
async fn own_application_initializes_without_network() {
    let profile = opentele2_core::api::ApiProfile {
        api_id: 1, api_hash: "synthetic".into(), device_model: "UserIO test".into(),
        system_version: "test".into(), app_version: "test".into(), lang_code: "en".into(),
        system_lang_code: "en".into(), lang_pack: String::new(),
    };
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let guard = userio_telegram_grammers::native::OwnershipGuard::live(path,"telegram:123",&[42u8;256]).unwrap();
    let prepared = userio_telegram_grammers::native::PreparedClient::own_application(&profile, guard);
    assert!(prepared.is_ok());
    drop(prepared);
}

#[test]
fn account_lock_rejects_second_owner() {
    let path = std::env::temp_dir().join(format!("userio-owner-{}",std::process::id()));
    let first = userio_telegram_grammers::native::AccountGuard::acquire(&path).unwrap();
    assert!(userio_telegram_grammers::native::AccountGuard::acquire(&path).is_err());
    drop(first);
    let second = userio_telegram_grammers::native::AccountGuard::acquire(&path).unwrap();
    drop(second);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn guarded_runner_releases_only_after_shutdown() {
    use userio_telegram_grammers::native::{OwnershipGuard, PreparedClient};
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let profile = opentele2_core::api::ApiProfile { api_id:1, api_hash:"synthetic".into(), device_model:"test".into(), system_version:"test".into(), app_version:"test".into(), lang_code:"en".into(), system_lang_code:"en".into(), lang_pack:String::new() };
    let key = [42u8; 256];
    let guard = OwnershipGuard::live(path,"telegram:123",&key).unwrap();
    let runner = PreparedClient::own_application(&profile,guard).unwrap().start();
    assert!(OwnershipGuard::live(path,"telegram:123",&key).is_err());
    runner.shutdown().await.unwrap();
    OwnershipGuard::live(path,"telegram:123",&key).expect("ownership must release after runner shutdown");
}

#[tokio::test(flavor = "current_thread")]
async fn failed_start_and_cancellation_release_guard_after_cleanup() {
    use userio_telegram_grammers::native::{OwnershipGuard, PreparedClient};
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let key = [33u8;256];
    let mut profile = opentele2_core::api::ApiProfile { api_id:0, api_hash:"synthetic".into(), device_model:"test".into(), system_version:"test".into(), app_version:"test".into(), lang_code:"en".into(), system_lang_code:"en".into(), lang_pack:String::new() };
    let guard = OwnershipGuard::live(path,"telegram:123",&key).unwrap();
    assert!(PreparedClient::own_application(&profile,guard).is_err());
    let guard = OwnershipGuard::live(path,"telegram:123",&key).unwrap();
    profile.api_id=1;
    let runner = PreparedClient::own_application(&profile,guard).unwrap().start();
    let task = tokio::spawn(runner.shutdown());
    task.abort();
    let _ = task.await;
    for _ in 0..100 {
        if let Ok(guard) = OwnershipGuard::live(path,"telegram:123",&key) { drop(guard); return; }
        tokio::task::yield_now().await;
    }
    panic!("guard did not release after runner termination");
}
