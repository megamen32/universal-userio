use super::*;
const ROSTER: &str = "First First 192.0.2.1:9092:9096; Second Second 192.0.2.2:9192:9196";
const MAP: &str = "12025550124 Second
";
const OWNER: &str = "+12025550123";
fn plan(
    caller: &str,
    host: bool,
    map: MapInput<'_>,
    roster: &str,
    primary: Option<&str>,
) -> Result<IncomingPlan, RouteError> {
    project_incoming(caller, OWNER, host, map, roster, primary)
}
#[test]
fn actual_named_guest_is_distinct_primary_and_no_redial_or_promotion() {
    assert_eq!(
        plan(OWNER, false, MapInput::Present(MAP), ROSTER, Some("First")),
        Ok(IncomingPlan::Primary)
    );
    assert_eq!(
        plan(
            "+1 (202) 555-0124",
            true,
            MapInput::Present(MAP),
            ROSTER,
            Some("First")
        ),
        Ok(IncomingPlan::NamedGuest {
            roster_index: 1,
            missing_host_admission: MissingActualHostAdmission,
            skip_qa_promotion: true,
            remember_redial: false,
            use_owner_keys: false
        })
    );
    for (caller, host) in [
        ("+12025550124", false),
        ("+12025550125", true),
        ("text 12025550124", true),
    ] {
        assert_eq!(
            plan(caller, host, MapInput::Present(MAP), ROSTER, Some("First")),
            Ok(IncomingPlan::OrdinaryGuest)
        );
    }
    assert_eq!(
        plan(
            "+12025550124",
            true,
            MapInput::Disabled,
            ROSTER,
            Some("First")
        ),
        Ok(IncomingPlan::OrdinaryGuest)
    );
}
#[test]
fn actual_malformed_duplicate_unregistered_primary_and_shared_endpoint_refuse() {
    for map in [
        "12025550124 on
",
        "12025550124 Missing
",
        "12025550124 First
",
        "12025550124 Second
12025550124 Second
",
        "12025550124 Second
12025550124 First
",
        "89995550124 Second
",
        "malformed
",
    ] {
        assert_eq!(
            plan(
                "+12025550124",
                true,
                MapInput::Present(map),
                ROSTER,
                Some("First")
            ),
            Err(RouteError::Unavailable)
        );
    }
    let duplicate = format!("{ROSTER}; Second Alias 192.0.2.3:9292:9296");
    let overlap = format!("{ROSTER}; Alias Alias 192.0.2.2:9192:9396");
    for roster in [
        duplicate.as_str(),
        overlap.as_str(),
        "First F 192.0.2.1:9092:9096; Second S 192.0.2.2:9192:9192",
        "First F 192.0.2.1:9092:9096; Second S 192.0.2.2:65536:9196",
    ] {
        assert_eq!(
            plan(
                "+12025550124",
                true,
                MapInput::Present(MAP),
                roster,
                Some("First")
            ),
            Err(RouteError::Unavailable)
        );
    }
    assert_eq!(
        plan(
            "+12025550124",
            true,
            MapInput::Unavailable,
            ROSTER,
            Some("First")
        ),
        Err(RouteError::Unavailable)
    );
    assert_eq!(
        plan(
            "+12025550124",
            false,
            MapInput::Unavailable,
            ROSTER,
            Some("First")
        ),
        Ok(IncomingPlan::OrdinaryGuest)
    );
}

#[test]
fn roster_legacy_skips_malformed_slots_and_preserves_canonical_aliases() {
    let roster =
        "discarded; First F fixture.invalid:9000:9001; Second S fixture.invalid:9_002:+9003";
    let routed = plan(
        "+12025550124",
        true,
        MapInput::Present("\u{85}12025550124\u{1f}Second\u{2028}"),
        roster,
        Some(" on "),
    );
    assert_eq!(
        routed,
        Ok(IncomingPlan::NamedGuest {
            roster_index: 1,
            missing_host_admission: MissingActualHostAdmission,
            skip_qa_promotion: true,
            remember_redial: false,
            use_owner_keys: false
        })
    );
    assert_eq!(
        project_incoming(
            "8 (999) 555-0124",
            "+12025550123",
            true,
            MapInput::Present("79995550124 Second"),
            roster,
            Some("First")
        ),
        routed
    );
    assert_eq!(
        plan(
            "+12025550124",
            true,
            MapInput::Present(MAP),
            roster,
            Some("Second")
        ),
        Err(RouteError::Unavailable)
    );
    assert_eq!(
        plan(
            "+12025550124",
            true,
            MapInput::Present("12025550124 Second\n170٠5550125 First"),
            roster,
            Some("First")
        ),
        Err(RouteError::Unavailable)
    );
}
