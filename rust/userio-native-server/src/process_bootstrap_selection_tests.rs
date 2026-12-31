use super::*;

#[test]
fn actual_legacy_defaults_and_fixed_selection_order() {
    let mut names = Vec::new();
    let config = select_nonsecret_startup(|name| {
        names.push(name);
        None
    })
    .unwrap();
    assert_eq!(
        names,
        [
            "USERIO_SUMMARY_MAINTENANCE_SECONDS",
            "USERIO_MATRIX_INBOUND_ACCOUNTS",
            "USERIO_QUESTION_PHONE_ENABLED",
            "USERIO_TELEMOST_LOCAL",
            "USERIO_TELEMOST_SSH_HOST",
            "USERIO_TELEGRAM_DELIVERY_RECONCILE_POLL_SECONDS",
        ]
    );
    assert_eq!(config.summary_interval(), Duration::from_secs(3600));
    assert_eq!(config.telegram_reconcile_interval(), Duration::from_secs(5));
    assert_eq!(
        config.voice_plan(),
        VoiceRuntimePlan {
            matrix_inbound: false,
            question_phone: false,
            telemost_recorder: false
        }
    );
    assert_eq!(config.recorder_mode(), None);
    let mut shutdown = Vec::new();
    assert_eq!(
        select_shutdown_drain(|name| {
            shutdown.push(name);
            None
        })
        .unwrap(),
        Duration::from_secs(3)
    );
    assert_eq!(shutdown, ["USERIO_SHUTDOWN_DRAIN_SECONDS"]);
}

#[test]
fn explicit_finite_clamps_and_existing_voice_selection() {
    let config = select_nonsecret_startup(|name| {
        Some(OsString::from(match name {
            "USERIO_SUMMARY_MAINTENANCE_SECONDS" => "90_000",
            "USERIO_MATRIX_INBOUND_ACCOUNTS" => " , fictional , ",
            "USERIO_QUESTION_PHONE_ENABLED" => " 1 ",
            "USERIO_TELEMOST_LOCAL" => "1",
            "USERIO_TELEMOST_SSH_HOST" => "unconfigured.invalid",
            "USERIO_TELEGRAM_DELIVERY_RECONCILE_POLL_SECONDS" => " 0 ",
            _ => panic!("unexpected setting"),
        }))
    })
    .unwrap();
    assert_eq!(config.summary_interval(), Duration::from_secs(86400));
    assert_eq!(config.telegram_reconcile_interval(), Duration::from_secs(1));
    assert_eq!(
        config.voice_plan(),
        VoiceRuntimePlan {
            matrix_inbound: true,
            question_phone: true,
            telemost_recorder: true
        }
    );
    assert_eq!(config.recorder_mode(), Some(RecorderMode::Local));
    for (raw, expected) in [("", 3.0), ("-4", 0.0), ("2.5", 2.5), (" 1e1 ", 10.0)] {
        assert_eq!(
            select_shutdown_drain(|_| Some(OsString::from(raw)))
                .unwrap()
                .as_secs_f64(),
            expected
        );
    }
}

#[test]
fn unsupported_or_malformed_timing_never_defaults() {
    for raw in [
        " ", "bad", "NaN", "inf", "-inf", "1__2", "1_e2", "_1", "1_", "1e999",
    ] {
        assert!(matches!(
            select_nonsecret_startup(|name| {
                assert_eq!(name, "USERIO_SUMMARY_MAINTENANCE_SECONDS");
                Some(OsString::from(raw))
            }),
            Err(ProcessBootstrapError::InvalidTiming(
                "USERIO_SUMMARY_MAINTENANCE_SECONDS"
            ))
        ));
        assert!(matches!(
            select_shutdown_drain(|_| Some(OsString::from(raw))),
            Err(ProcessBootstrapError::InvalidTiming(
                "USERIO_SHUTDOWN_DRAIN_SECONDS"
            ))
        ));
    }
    assert!(matches!(
        select_shutdown_drain(|_| Some(OsString::from("1e100"))),
        Err(ProcessBootstrapError::InvalidTiming(
            "USERIO_SHUTDOWN_DRAIN_SECONDS"
        ))
    ));
}

#[cfg(unix)]
#[test]
fn unavailable_non_utf8_selected_value_refused() {
    use std::os::unix::ffi::OsStringExt;
    assert!(matches!(
        select_nonsecret_startup(|_| Some(OsString::from_vec(vec![0xff]))),
        Err(ProcessBootstrapError::InvalidText(
            "USERIO_SUMMARY_MAINTENANCE_SECONDS"
        ))
    ));
}

#[test]
fn selected_summary_interval_drives_periodic_due_observations() {
    let config = select_nonsecret_startup(|name| {
        (name == "USERIO_SUMMARY_MAINTENANCE_SECONDS").then(|| OsString::from("120.5"))
    })
    .unwrap();
    let mut timer = config.summary_schedule(Duration::ZERO).unwrap();
    assert!(!timer.take_due(Duration::from_millis(120499)).unwrap());
    assert!(timer.take_due(Duration::from_millis(120500)).unwrap());
    assert!(!timer.take_due(Duration::from_millis(120500)).unwrap());
}
