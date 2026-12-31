use super::*;
use std::cell::RefCell;

#[test]
fn actual_receiver_cleanup_runs_once_after_loop_success_or_fatal_error() {
    for fatal in [false, true] {
        let seen = RefCell::new(Vec::new());
        let result = run_accept_and_drain(
            || {
                seen.borrow_mut().push("accept");
                if fatal {
                    Err(io::Error::from(io::ErrorKind::ConnectionAborted))
                } else {
                    Ok(())
                }
            },
            || {
                seen.borrow_mut().push("drain");
                Ok(())
            },
        );
        assert_eq!(*seen.borrow(), ["accept", "drain"]);
        if fatal {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
        } else {
            assert!(result.is_ok());
        }
    }
}

#[test]
fn cleanup_failure_is_never_success_and_does_not_hide_primary_loop_failure() {
    for fatal in [false, true] {
        let seen = RefCell::new(Vec::new());
        let result = run_accept_and_drain(
            || {
                seen.borrow_mut().push("accept");
                if fatal {
                    Err(io::Error::from(io::ErrorKind::ConnectionAborted))
                } else {
                    Ok(())
                }
            },
            || {
                seen.borrow_mut().push("drain");
                Err(io::Error::from(io::ErrorKind::TimedOut))
            },
        );
        assert_eq!(*seen.borrow(), ["accept", "drain"]);
        assert_eq!(
            result.unwrap_err().kind(),
            if fatal {
                io::ErrorKind::ConnectionAborted
            } else {
                io::ErrorKind::TimedOut
            }
        );
    }
}
