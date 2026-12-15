use userio_telegram_grammers::candidate::Candidate;
static TEST_LOCK:std::sync::Mutex<()> = std::sync::Mutex::new(());

#[tokio::test(flavor="current_thread")]
async fn fresh_candidate_is_private_and_never_replaces_previous_on_drop() {
    let _serial=TEST_LOCK.lock().unwrap();
    let root=tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(),std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let destination=root.path().join("confirmed.sqlite");
    std::fs::write(&destination,b"previous").unwrap();
    let candidate=Candidate::create(root.path(),"telegram:123").await.unwrap();
    assert!(Candidate::create(root.path(),"telegram:123").await.is_err());
    let another=Candidate::create(root.path(),"telegram:456").await.unwrap();
    let count=std::fs::read_dir(root.path()).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().starts_with("candidate-")).count();
    assert_eq!(count,2);
    drop(another);
    drop(candidate);
    assert_eq!(std::fs::read(destination).unwrap(),b"previous");
    assert_eq!(std::fs::read_dir(root.path()).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().starts_with("candidate-")).count(),0);
}

#[tokio::test(flavor="current_thread")]
async fn candidate_builds_real_client_without_exposing_or_connecting() {
    let _serial=TEST_LOCK.lock().unwrap();
    let root=tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(),std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let candidate=Candidate::create(root.path(),"telegram:123").await.unwrap();
    let profile=opentele2_core::api::ApiProfile { api_id:1,api_hash:"synthetic".into(),device_model:"test".into(),system_version:"test".into(),app_version:"test".into(),lang_code:"en".into(),system_lang_code:"en".into(),lang_pack:String::new() };
    let prepared=candidate.bind(profile).unwrap();
    assert!(prepared.validate().is_ok());
    drop(prepared);
    assert!(Candidate::create(root.path(),"telegram:123").await.is_ok());
}

#[tokio::test(flavor="current_thread")]
async fn swapped_candidate_is_rejected_without_removing_replacement() {
    let _serial=TEST_LOCK.lock().unwrap();
    let root=tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(),std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let candidate=Candidate::create(root.path(),"telegram:123").await.unwrap();
    let profile=opentele2_core::api::ApiProfile { api_id:1,api_hash:"synthetic".into(),device_model:"test".into(),system_version:"test".into(),app_version:"test".into(),lang_code:"en".into(),system_lang_code:"en".into(),lang_pack:String::new() };
    let prepared=candidate.bind(profile).unwrap();
    let path=std::fs::read_dir(root.path()).unwrap().filter_map(Result::ok).find(|e| e.file_name().to_string_lossy().starts_with("candidate-")).unwrap().path();
    std::fs::rename(&path,root.path().join("original")).unwrap();
    std::fs::write(&path,b"replacement").unwrap();
    assert!(prepared.validate().is_err());
    drop(prepared);
    assert_eq!(std::fs::read(&path).unwrap(),b"replacement");
}

