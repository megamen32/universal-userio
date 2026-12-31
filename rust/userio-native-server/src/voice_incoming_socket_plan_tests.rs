use super::*;
#[test]
fn actual_legacy_fixed_group_source_and_sibling_path() {
    let mut keys = Vec::new();
    let plan = select_plan(Path::new("/fixture/run/control.sock"), |key| {
        keys.push(key);
        Some(OsString::from("2147483647"))
    })
    .unwrap();
    assert_eq!(keys, ["AGENTCALL_INCOMING_SOCKET_GID"]);
    assert_eq!(plan.path, Path::new("/fixture/run/incoming.sock"));
    assert_eq!(plan.mode, 0o660);
    assert_eq!(plan.group, GroupSelection::Configured(2147483647));
    assert_eq!(plan.peer, MissingAuthenticatedPeer);
    let absent = select_plan(Path::new("control.sock"), |_| None).unwrap();
    assert_eq!(absent.path, Path::new("incoming.sock"));
    assert_eq!(absent.group, GroupSelection::UnresolvedAsterisk);
}
#[test]
fn refuses_noncanonical_gid_and_invalid_control_path() {
    for raw in [
        "",
        "0",
        "01",
        "-1",
        "+1",
        "1 ",
        " 1",
        "٢",
        "2147483648",
        "99999999999",
        "1_000",
    ] {
        assert_eq!(
            select_plan(Path::new("/fixture/control.sock"), |_| Some(
                OsString::from(raw)
            )),
            Err(PlanError::InvalidGroup)
        );
    }
    assert_eq!(
        select_plan(Path::new("/"), |_| None),
        Err(PlanError::InvalidControlPath)
    );
    assert_eq!(
        select_plan(Path::new("/fixture/incoming.sock"), |_| None),
        Err(PlanError::InvalidControlPath)
    );
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        assert_eq!(
            select_plan(Path::new("/fixture/control.sock"), |_| Some(
                OsString::from_vec(vec![0xff])
            )),
            Err(PlanError::InvalidGroup)
        );
    }
}
