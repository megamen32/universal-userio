use super::*;
fn options() -> Vec<String> {
    [
        "THREADSAFE=1",
        "MUTEX_PTHREADS",
        "ENABLE_LOCKING_STYLE=0",
        "DEFAULT_SYNCHRONOUS=2",
        "COMPILER=gcc-12.2.0",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}
#[test]
fn fictional_exact_necessary_metadata_not_build_manifest() {
    let raw = options();
    assert!(check_projection(
        AUDITED_SQLITE_VERSION as i32,
        AUDITED_SQLITE_SOURCE_ID,
        1,
        &raw
    )
    .is_ok());
    assert_eq!(
        check_projection(3_049_002, AUDITED_SQLITE_SOURCE_ID, 1, &raw).err(),
        Some(RuntimeIdentityError::VersionUnreviewed)
    );
    assert_eq!(
        check_projection(AUDITED_SQLITE_VERSION as i32, "different-source", 1, &raw).err(),
        Some(RuntimeIdentityError::SourceUnreviewed)
    );
    assert_eq!(
        check_projection(
            AUDITED_SQLITE_VERSION as i32,
            AUDITED_SQLITE_SOURCE_ID,
            2,
            &raw
        )
        .err(),
        Some(RuntimeIdentityError::UnsupportedCompileOptions)
    );
}
#[test]
fn fictional_diagnostics_refuse_omitted_ambiguous_or_alternate_build() {
    assert_eq!(
        parse_options(&[]).err(),
        Some(RuntimeIdentityError::DiagnosticsUnavailable)
    );
    let mut raw = options();
    raw.push("THREADSAFE=1".to_owned());
    assert_eq!(
        parse_options(&raw).err(),
        Some(RuntimeIdentityError::DiagnosticsInconsistent)
    );
    for name in FORBIDDEN {
        let mut raw = options();
        raw.push((*name).to_owned());
        assert_eq!(
            parse_options(&raw).err(),
            Some(RuntimeIdentityError::UnsupportedCompileOptions)
        );
    }
    let mut raw = options();
    raw.push("DEFAULT_LOCKING_MODE=1".to_owned());
    assert_eq!(
        parse_options(&raw).err(),
        Some(RuntimeIdentityError::UnsupportedCompileOptions)
    );
    let mut raw = options();
    raw.retain(|v| v != "MUTEX_PTHREADS");
    assert_eq!(
        parse_options(&raw).err(),
        Some(RuntimeIdentityError::UnsupportedCompileOptions)
    );
}
