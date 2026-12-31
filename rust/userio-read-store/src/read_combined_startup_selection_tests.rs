use super::*;
use crate::auth_startup_config::{fictional_auth_startup, fictional_auth_startup_with_inbound};
use std::cell::RefCell;
use std::ffi::OsString;

fn selected_read(path: Option<&str>) -> Result<ProcessSelectedReadStartup, ReadStartupError> {
    super::super::select_startup(|name| match name {
        "USERIO_DB_PATH" => path.map(OsString::from),
        "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
        _ => panic!("unexpected fictional selector"),
    })
}

#[test]
fn exact_existing_selections_retained_in_order_without_open() {
    let calls = RefCell::new(Vec::new());
    let paired = select_from(
        || {
            calls.borrow_mut().push("read");
            selected_read(Some("fictional-path-a"))
        },
        || {
            calls.borrow_mut().push("auth");
            fictional_auth_startup("fictional-service-a", "")
        },
    )
    .unwrap();
    assert_eq!(*calls.borrow(), ["read", "auth"]);
    let (read, auth) = paired.selected_pair();
    assert_eq!(
        read.config().database_path(),
        std::path::Path::new("fictional-path-a")
    );
    assert_eq!(paired.dependency_state(), ReadDependencyState::Unverified);
    assert_eq!(read.dependency_state(), ReadDependencyState::Unverified);
    assert!(auth
        .empty_inbound_registration_witness()
        .unwrap()
        .proves_no_inbound_match_for(auth));
}

#[test]
fn missing_read_never_selects_auth_and_invalid_auth_never_returns_pair() {
    assert!(matches!(
        select_from(
            || selected_read(None),
            || panic!("auth selection must not run")
        ),
        Err(CombinedStartupSelectionError::Read(_))
    ));
    assert!(matches!(
        select_from(
            || selected_read(Some("fictional-path")),
            || fictional_auth_startup("", "")
        ),
        Err(CombinedStartupSelectionError::Auth(
            AuthStartupError::RequiredService
        ))
    ));
    assert!(matches!(
        select_from(
            || selected_read(Some("fictional-path")),
            || fictional_auth_startup_with_inbound("fictional-service", Some("{"))
        ),
        Err(CombinedStartupSelectionError::Auth(
            AuthStartupError::InvalidInboundConfiguration
        ))
    ));
    assert!(matches!(
        select_from(
            || selected_read(Some("fictional-path")),
            || Err(AuthStartupError::Unavailable)
        ),
        Err(CombinedStartupSelectionError::Auth(
            AuthStartupError::Unavailable
        ))
    ));
}

#[test]
fn nonempty_inbound_and_foreign_observation_never_prove_pair() {
    assert!(matches!(
        select_from(
            || selected_read(Some("fictional-path")),
            || fictional_auth_startup_with_inbound("fictional-service", Some("[{}]"))
        ),
        Err(CombinedStartupSelectionError::InboundUnproved)
    ));
    let a = select_from(
        || selected_read(Some("fictional-path")),
        || fictional_auth_startup("fictional-service", ""),
    )
    .unwrap();
    let b = select_from(
        || selected_read(Some("fictional-path")),
        || fictional_auth_startup("fictional-service", ""),
    )
    .unwrap();
    let (_, a_auth) = a.selected_pair();
    let (_, b_auth) = b.selected_pair();
    let witness = a_auth.empty_inbound_registration_witness().unwrap();
    assert!(witness.proves_no_inbound_match_for(a_auth));
    assert!(!witness.proves_no_inbound_match_for(b_auth));
    assert_eq!(b.dependency_state(), ReadDependencyState::Unverified);
}
