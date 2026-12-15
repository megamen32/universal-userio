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

#[test]
fn own_application_initializes_without_network() {
    let profile = opentele2_core::api::ApiProfile {
        api_id: 1, api_hash: "synthetic".into(), device_model: "UserIO test".into(),
        system_version: "test".into(), app_version: "test".into(), lang_code: "en".into(),
        system_lang_code: "en".into(), lang_pack: String::new(),
    };
    let path = std::env::temp_dir().join(format!("userio-prepare-{}",std::process::id()));
    let guard = userio_telegram_grammers::native::AccountGuard::acquire(&path).unwrap();
    let prepared = userio_telegram_grammers::native::PreparedClient::own_application(&profile, guard);
    assert!(prepared.is_ok());
    drop(prepared);
    std::fs::remove_file(path).unwrap();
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
