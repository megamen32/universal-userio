use super::*;

#[test]
fn nested_guards_return_actual_unfinished_count_at_zero_timeout() {
    let owner = InFlightRequests::new();
    assert_eq!(owner.drain(Duration::ZERO), Ok(0));
    let outer = owner.track().unwrap();
    assert_eq!(owner.drain(Duration::ZERO), Ok(1));
    {
        let _inner = owner.track().unwrap();
        assert_eq!(owner.drain(Duration::ZERO), Ok(2));
    }
    assert_eq!(owner.drain(Duration::ZERO), Ok(1));
    drop(outer);
    assert_eq!(owner.drain(Duration::ZERO), Ok(0));
}

#[test]
fn actual_unwinding_releases_tracked_request() {
    let owner = InFlightRequests::new();
    let result = std::panic::catch_unwind(|| {
        let _guard = owner.track().unwrap();
        panic!("fictional handler unwind");
    });
    assert!(result.is_err());
    assert_eq!(owner.drain(Duration::ZERO), Ok(0));
}

#[test]
fn bounded_wait_released_or_unfinished_without_cancellation() {
    let owner = InFlightRequests::new();
    let guard = owner.track().unwrap();
    assert_eq!(owner.drain(Duration::from_millis(1)), Ok(1));
    // The timeout has not released or cancelled the owned handler.
    assert_eq!(owner.drain(Duration::ZERO), Ok(1));
    drop(guard);
    assert_eq!(owner.drain(Duration::ZERO), Ok(0));
    // Pure synthetic scoped thread, no worker process or external effects.
    std::thread::scope(|scope| {
        let guard = owner.track().unwrap();
        scope.spawn(move || drop(guard));
        assert_eq!(owner.drain(Duration::from_secs(2)), Ok(0));
    });
}

#[test]
fn poisoned_and_overflow_states_never_report_clean_completion() {
    let owner = InFlightRequests::new();
    let guard = owner.track().unwrap();
    let _ = std::panic::catch_unwind(|| {
        let _state = owner.state.lock().unwrap();
        panic!("fictional lock interruption");
    });
    drop(guard);
    assert_eq!(owner.drain(Duration::ZERO), Err(InFlightError::Poisoned));
    assert!(matches!(owner.track(), Err(InFlightError::Poisoned)));
    let owner = InFlightRequests::new();
    owner.state.lock().unwrap().count = usize::MAX;
    assert!(matches!(owner.track(), Err(InFlightError::Overflow)));
    assert_eq!(owner.drain(Duration::ZERO), Ok(usize::MAX));
}
