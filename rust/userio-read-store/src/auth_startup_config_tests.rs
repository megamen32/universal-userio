use super::*;

#[test]
fn exact_required_service_and_optional_policy_selection() {
    let mut selected = Vec::new();
    let config = select_auth_startup(|name| {
        selected.push(name.to_owned());
        Ok(match name {
            SERVICE => Some(OsString::from("  fictional-service  ")),
            PROXY => Some(OsString::from(" fictional-proxy ")),
            VISITORS => Some(OsString::from(" Fictional.Invalid., SECOND.invalid ")),
            INBOUND => Some(OsString::from("[]")),
            _ => panic!("unexpected field"),
        })
    })
    .unwrap();
    assert_eq!(selected, [SERVICE, PROXY, VISITORS, INBOUND]);
    let inbound = config.empty_inbound_registration_witness().unwrap();
    assert!(inbound.proves_no_inbound_match_for(&config));
    assert!(config
        .match_service("Bearer fictional-service")
        .unwrap()
        .is_some());
    assert!(config
        .match_service("Bearer foreign-service")
        .unwrap()
        .is_none());
    assert!(config
        .match_proxy(
            ProxyRouteEligibility::Allowed,
            Some("1"),
            " fictional-proxy "
        )
        .unwrap()
        .is_some());
    assert!(config
        .match_proxy(ProxyRouteEligibility::Allowed, Some("1"), "fictional-proxy")
        .unwrap()
        .is_none());
    assert!(config
        .match_proxy(
            ProxyRouteEligibility::Denied,
            Some("1"),
            " fictional-proxy "
        )
        .unwrap()
        .is_none());
    assert!(config.visitor_hosts().allows(&["fictional.invalid"]));
    assert!(config.visitor_hosts().allows(&["SECOND.invalid."]));
    assert!(!config.visitor_hosts().allows(&["foreign.invalid"]));
}

#[test]
fn no_value_is_distinct_from_unknown_or_invalid_selection() {
    for missing in [None, Some(OsString::from(" \u{001c} "))] {
        let mut selected = Vec::new();
        let result = select_auth_startup(|name| {
            selected.push(name.to_owned());
            Ok(missing.clone())
        });
        assert!(matches!(result, Err(AuthStartupError::RequiredService)));
        assert_eq!(selected, [SERVICE]);
    }
    let config = select_auth_startup(|name| {
        Ok((name == SERVICE).then(|| OsString::from("fictional-service")))
    })
    .unwrap();
    assert!(config
        .match_proxy(ProxyRouteEligibility::Allowed, Some("1"), "fictional")
        .unwrap()
        .is_none());
    assert!(!config.visitor_hosts().allows(&["fictional.invalid"]));
    assert!(config.empty_inbound_registration_witness().is_some());
    for unavailable in [SERVICE, PROXY, VISITORS, INBOUND] {
        let result = select_auth_startup(|name| {
            if name == unavailable {
                Err(AuthStartupError::Unavailable)
            } else {
                Ok((name == SERVICE).then(|| OsString::from("fictional-service")))
            }
        });
        assert!(matches!(result, Err(AuthStartupError::Unavailable)));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        for invalid in [SERVICE, PROXY, VISITORS, INBOUND] {
            let result = select_auth_startup(|name| {
                Ok(if name == invalid {
                    Some(OsString::from_vec(vec![0xff]))
                } else {
                    (name == SERVICE).then(|| OsString::from("fictional-service"))
                })
            });
            assert!(matches!(result, Err(AuthStartupError::InvalidText)));
        }
    }
}

fn with_selected_inbound(raw: Option<&str>) -> Result<SelectedAuthStartup, AuthStartupError> {
    select_auth_startup(|name| {
        Ok(match name {
            SERVICE => Some(OsString::from("fictional-service")),
            PROXY | VISITORS => None,
            INBOUND => raw.map(OsString::from),
            _ => panic!("unexpected field"),
        })
    })
}

#[test]
fn exact_selected_empty_array_or_legacy_absence_is_only_negative_witness() {
    for raw in [None, Some("[]"), Some(" \n[\t ]\r ")] {
        let config = with_selected_inbound(raw).unwrap();
        let witness = config.empty_inbound_registration_witness().unwrap();
        assert!(witness.proves_no_inbound_match_for(&config));
        let separately_selected = with_selected_inbound(raw).unwrap();
        assert!(!witness.proves_no_inbound_match_for(&separately_selected));
    }
}

#[test]
fn exact_selected_nonempty_inbound_identity_is_not_an_empty_witness() {
    let raw = r#"[{"user_id":"fictional-owner","account_ref":"telegram:fixture","token_file":"/fixture/inbound"}]"#;
    let config = with_selected_inbound(Some(raw)).unwrap();
    assert!(config.matches_selected_inbound_config(Some(raw)));
    assert!(!config.matches_selected_inbound_config(Some("[]")));
    assert!(!config.matches_selected_inbound_config(None));
    assert!(config.empty_inbound_registration_witness().is_none());
}

#[test]
fn nonempty_or_malformed_inbound_configuration_cannot_prove_no_match() {
    for raw in [
        "[null]",
        "[{}]",
        r#"[{"user_id":"fictional-user","account_ref":"fictional-account","token_file":"fictional-reference"}]"#,
    ] {
        let config = with_selected_inbound(Some(raw)).unwrap();
        assert!(config.empty_inbound_registration_witness().is_none());
    }
    for raw in ["", " ", "null", "{}", "0", "[", "[] trailing"] {
        assert!(matches!(
            with_selected_inbound(Some(raw)),
            Err(AuthStartupError::InvalidInboundConfiguration)
        ));
    }
}
