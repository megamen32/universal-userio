use super::*;

#[test]
fn drain_tracks_existing_control_and_prepared_audio_until_complete() {
    let mut state = VoiceGatewayLifecycle::default();
    assert!(state.begin_admission().unwrap());
    assert_eq!(state.active_admissions(), 1);
    assert_eq!(
        state.maintenance("drain", 1).unwrap(),
        (true, 1, 0, 1, false)
    );
    assert!(!state.begin_admission().unwrap());
    assert!(state.draining());
    assert!(!state.allows_audio(false));
    assert!(state.allows_audio(true));
    state.end_admission().unwrap();
    state.begin_audio().unwrap();
    assert_eq!(state.active_audio(), 1);
    assert_eq!(
        state.maintenance("status", 0).unwrap(),
        (true, 0, 1, 0, false)
    );
    state.end_audio().unwrap();
    assert_eq!(
        state.maintenance("status", 0).unwrap(),
        (true, 0, 0, 0, true)
    );
    assert_eq!(
        state.maintenance("open", 0).unwrap(),
        (false, 0, 0, 0, false)
    );
    assert!(state.allows_audio(false));
}

#[test]
fn unsupported_action_and_counter_underflow_never_create_safe_receipt() {
    let mut state = VoiceGatewayLifecycle::default();
    assert_eq!(
        state.end_admission(),
        Err(VoiceLifecycleError::CounterInvariant)
    );
    assert_eq!(
        state.maintenance("drain", 0),
        Err(VoiceLifecycleError::CounterInvariant)
    );
    assert!(!state.allows_audio(true));
    let mut state = VoiceGatewayLifecycle::default();
    assert_eq!(
        state.end_audio(),
        Err(VoiceLifecycleError::CounterInvariant)
    );
    assert_eq!(
        state.maintenance("status", 0),
        Err(VoiceLifecycleError::CounterInvariant)
    );
    let mut state = VoiceGatewayLifecycle::default();
    assert_eq!(
        state.maintenance("wrong", 0),
        Err(VoiceLifecycleError::UnsupportedAction)
    );
    assert_eq!(
        state.maintenance("status", 0).unwrap(),
        (false, 0, 0, 0, false)
    );
    state.begin_audio().unwrap();
    assert_eq!(state.active_audio(), 1);
    assert_eq!(
        state.maintenance("drain", 0).unwrap(),
        (true, 0, 1, 0, false)
    );
    assert_eq!(
        state.maintenance("status", 5).unwrap(),
        (true, 0, 1, 5, false)
    );
    state.end_audio().unwrap();
    assert_eq!(
        state.maintenance("status", 5).unwrap(),
        (true, 0, 0, 5, false)
    );
}

#[test]
fn transport_custody_excludes_other_routes_and_stale_release() {
    let mut state = VoiceGatewayLifecycle::default();
    let first = state
        .acquire_transport("matrix_answer_transport")
        .unwrap()
        .unwrap();
    assert_eq!(state.acquire_transport("matrix_transport"), Ok(None));
    assert_eq!(state.acquire_transport("telegram_transport"), Ok(None));
    assert_eq!(
        state.maintenance("drain", 0).unwrap(),
        (true, 0, 0, 0, false)
    );
    assert!(state.release_transport(first + 1).is_err());
    assert_eq!(state.acquire_transport("telegram_transport"), Ok(None));
    state.release_transport(first).unwrap();
    assert_eq!(
        state.maintenance("status", 0).unwrap(),
        (true, 0, 0, 0, true)
    );
    state.maintenance("open", 0).unwrap();
    assert!(state.acquire_transport("unrecognized").is_err());
    let second = state
        .acquire_transport("telegram_transport")
        .unwrap()
        .unwrap();
    assert_ne!(first, second);
    assert!(state.release_transport(first).is_err());
    assert_eq!(state.acquire_transport("matrix_answer_transport"), Ok(None));
    state.release_transport(second).unwrap();
    assert!(state
        .acquire_transport("matrix_transport")
        .unwrap()
        .is_some());
}
