use userio_telegram_grammers::candidate::Candidate;

#[tokio::test(flavor="current_thread")]
async fn fresh_candidate_is_private_and_never_replaces_previous_on_drop() {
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
