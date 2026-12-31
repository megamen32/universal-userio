use super::*;
use std::cell::{Cell, RefCell};

#[test]
fn partial_response_writes_share_one_monotonic_budget() {
    let start = Instant::now();
    let elapsed = Cell::new(Duration::ZERO);
    let remaining = RefCell::new(Vec::new());
    let sent = RefCell::new(Vec::new());
    let result = write_response_before(
        b"abcd",
        start + Duration::from_secs(2),
        || start + elapsed.get(),
        |bytes, timeout| {
            remaining.borrow_mut().push(timeout);
            sent.borrow_mut().push(bytes[0]);
            elapsed.set(elapsed.get() + Duration::from_millis(300));
            Ok(1)
        },
    );
    assert!(result.is_ok());
    assert_eq!(*sent.borrow(), b"abcd");
    assert_eq!(
        *remaining.borrow(),
        [
            Duration::from_millis(2000),
            Duration::from_millis(1700),
            Duration::from_millis(1400),
            Duration::from_millis(1100)
        ]
    );
}

#[test]
fn slow_partial_progress_never_extends_inflight_response_forever() {
    let start = Instant::now();
    let elapsed = Cell::new(Duration::ZERO);
    let sent = RefCell::new(Vec::new());
    let result = write_response_before(
        b"abcd",
        start + Duration::from_secs(2),
        || start + elapsed.get(),
        |bytes, _timeout| {
            sent.borrow_mut().push(bytes[0]);
            elapsed.set(elapsed.get() + Duration::from_secs(1));
            Ok(1)
        },
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(*sent.borrow(), b"ab");
}

#[test]
fn interrupted_and_zero_progress_do_not_restart_the_budget_or_retry_delivery() {
    let start = Instant::now();
    let elapsed = Cell::new(Duration::ZERO);
    let calls = Cell::new(0);
    let result = write_response_before(
        b"a",
        start + Duration::from_secs(2),
        || start + elapsed.get(),
        |_, remaining| {
            let count = calls.get();
            calls.set(count + 1);
            match count {
                0 => {
                    assert_eq!(remaining, Duration::from_secs(2));
                    elapsed.set(Duration::from_millis(1500));
                    Err(io::Error::from(io::ErrorKind::Interrupted))
                }
                1 => {
                    assert_eq!(remaining, Duration::from_millis(500));
                    elapsed.set(Duration::from_secs(2));
                    Err(io::Error::from(io::ErrorKind::Interrupted))
                }
                _ => panic!("deadline must refuse before another write"),
            }
        },
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(calls.get(), 2);
    let calls = Cell::new(0);
    let result = write_response_before(
        b"a",
        start + Duration::from_secs(2),
        || start,
        |_, _| {
            calls.set(calls.get() + 1);
            Ok(0)
        },
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WriteZero);
    assert_eq!(calls.get(), 1);
}

#[test]
fn final_progress_after_deadline_is_not_replayed() {
    let start = Instant::now();
    let elapsed = Cell::new(Duration::ZERO);
    let calls = Cell::new(0);
    let result = write_response_before(
        b"a",
        start + Duration::from_secs(2),
        || start + elapsed.get(),
        |_, _| {
            calls.set(calls.get() + 1);
            elapsed.set(Duration::from_millis(2100));
            Ok(1)
        },
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(calls.get(), 1);
}
