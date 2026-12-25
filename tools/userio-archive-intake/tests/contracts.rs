use std::path::Path;
use userio_agentcall_archive::{mount, wire};

#[test]
fn exact_mount_and_escaped_paths() {
    let text = "88 1 8:1 / /approved\\040path rw - ext4 /dev/fixture rw\n";
    let entries = mount::parse(text).unwrap();
    let selected = mount::select(
        Path::new("/approved path/recordings"),
        "/approved path",
        &entries,
    )
    .unwrap();
    assert_eq!(selected.mountpoint, "/approved path");
    assert!(mount::select(
        Path::new("/approved path/recordings"),
        "/approved path/recordings",
        &entries
    )
    .is_err());
    let nested = mount::parse(&format!(
        "{text}89 88 0:5 / /approved\\040path/recordings rw - tmpfs tmpfs rw\n"
    ))
    .unwrap();
    assert!(mount::select(
        Path::new("/approved path/recordings"),
        "/approved path",
        &nested
    )
    .is_err());
}

#[test]
fn archive_scope_and_fingerprint_are_strict() {
    let files = wire::NAMES
        .into_iter()
        .map(|name| {
            (
                name.to_string(),
                wire::Member {
                    bytes: 0,
                    sha256: wire::digest(b""),
                },
            )
        })
        .collect();
    let built = wire::build(
        "22222222-3333-4444-8555-666666666666",
        "phone100",
        &format!("phone:v1:{}", "a".repeat(64)),
        files,
    )
    .unwrap();
    let mut descriptor = wire::value(&built).unwrap();
    assert!(wire::validate(&descriptor).is_ok());
    descriptor["files"]["caller.wav"]["bytes"] = serde_json::json!(true);
    assert!(wire::validate(&descriptor).is_err());
}

#[test]
fn native_rename_preserves_foreign_directory() {
    use std::fs;
    let base = tempfile::tempdir().unwrap();
    let staged = base.path().join("staged");
    let foreign = base.path().join("foreign");
    fs::create_dir(&staged).unwrap();
    fs::create_dir(&foreign).unwrap();
    fs::write(staged.join("fixture"), b"synthetic").unwrap();
    assert_eq!(
        userio_agentcall_archive::files::install_noreplace(&staged, &foreign),
        Err(userio_agentcall_archive::Failure::Collision)
    );
    assert_eq!(fs::read_dir(&foreign).unwrap().count(), 0);
    assert_eq!(fs::read(staged.join("fixture")).unwrap(), b"synthetic");
}
