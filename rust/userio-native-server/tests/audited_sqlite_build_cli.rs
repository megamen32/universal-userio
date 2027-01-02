#![cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    feature = "audited-writer-sqlite"
))]
use std::process::Command;

#[test]
fn actual_bundled_runtime_diagnostic_never_starts_listener() {
    let binary = env!("CARGO_BIN_EXE_userio-native-server");
    let output = Command::new(binary)
        .arg("--check-audited-writer-sqlite")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "AUDITED_WRITER_SQLITE=compatible\n"
    );
    let invalid = Command::new(binary)
        .args(["--check-audited-writer-sqlite", "--port", "1"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
}
