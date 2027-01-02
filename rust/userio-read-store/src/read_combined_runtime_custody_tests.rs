use super::super::super::{select_startup, trusted_composition::tests::Fixture};
use super::super::select_from;
use super::*;
use crate::auth_startup_config::fictional_auth_startup;
use std::{fs, os::unix::fs::symlink, path::Path};

fn selected(path: &Path) -> ProcessSelectedReadAndAuth {
    select_from(
        || {
            select_startup(|name| match name {
                "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
                "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
                _ => panic!("unexpected fictional selector"),
            })
        },
        || fictional_auth_startup("fictional-combined", ""),
    )
    .unwrap()
}

#[test]
fn same_selected_fixture_open_retains_auth_and_no_admission() {
    let f = Fixture::new();
    let path = f.schema_database("combined.sqlite", "");
    let before = fs::read(&path).unwrap();
    let opened = selected(&path).open_combined_read_runtime().unwrap();
    let (runtime, auth) = opened.retained_pair();
    assert_eq!(opened.dependency_state(), ReadDependencyState::Unverified);
    assert_eq!(runtime.serve_verified(None).status, 503);
    assert!(auth
        .empty_inbound_registration_witness()
        .unwrap()
        .proves_no_inbound_match_for(auth));
    let other = selected(&path).open_combined_read_runtime().unwrap();
    let (_, other_auth) = other.retained_pair();
    assert!(!auth
        .empty_inbound_registration_witness()
        .unwrap()
        .proves_no_inbound_match_for(other_auth));
    drop(other);
    drop(opened);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn missing_and_substituted_path_never_return_runtime_or_create_file() {
    let f = Fixture::new();
    let path = f.schema_database("combined.sqlite", "");
    let missing = path.with_file_name("missing.sqlite");
    assert!(selected(&missing).open_combined_read_runtime().is_err());
    assert!(!missing.exists());
    let alias = path.with_file_name("substituted.sqlite");
    symlink(&path, &alias).unwrap();
    assert!(selected(&alias).open_combined_read_runtime().is_err());
}
