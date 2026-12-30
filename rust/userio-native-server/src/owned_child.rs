//! Linux transport for an already-created, exclusively owned std Child.
//!
//! The caller must be the sole reaper (no competing waitpid, SIGCHLD auto-reap,
//! or duplicated child ownership). No launch, process-group signal, numeric
//! PID signalling fallback, or external process selection is provided.

use crate::worker_lifecycle::OwnedWorkerHandle;
use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    process::Child,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopSignal {
    Graceful,
    Force,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Attempt {
    None,
    Sent,
    Uncertain,
}

// Private seam for fixtures: no public constructor can supply a transport.
trait ChildPrimitive {
    fn try_reap(&mut self) -> io::Result<Option<bool>>;
    fn send(&mut self, signal: StopSignal) -> io::Result<()>;
}

struct ChildControl<P> {
    primitive: P,
    terminal: Option<bool>,
    graceful: Attempt,
    forced: Attempt,
}

impl<P: ChildPrimitive> ChildControl<P> {
    fn new(primitive: P, terminal: Option<bool>) -> Self {
        Self {
            primitive,
            terminal,
            graceful: Attempt::None,
            forced: Attempt::None,
        }
    }

    fn try_reap(&mut self) -> io::Result<Option<bool>> {
        if self.terminal.is_none() {
            self.terminal = self.primitive.try_reap()?;
        }
        Ok(self.terminal)
    }

    fn request(&mut self, signal: StopSignal) -> io::Result<()> {
        // Always confirm still owned and not reaped before any signal.
        if self.try_reap()?.is_some() {
            return Ok(());
        }
        if (signal == StopSignal::Force && self.graceful == Attempt::None)
            || (signal == StopSignal::Graceful && self.forced != Attempt::None)
        {
            return Err(io::Error::other("invalid owned-child stop ordering"));
        }
        let attempt = match signal {
            StopSignal::Graceful => &mut self.graceful,
            StopSignal::Force => &mut self.forced,
        };
        match *attempt {
            Attempt::Sent => return Ok(()),
            Attempt::Uncertain => return Err(io::Error::other("previous stop attempt uncertain")),
            Attempt::None => (),
        }
        // An error may mean an effect occurred. Never send the same signal
        // again; retain the Child until confirmed terminal/reaped.
        *attempt = Attempt::Uncertain;
        match self.primitive.send(signal) {
            Ok(()) => {
                *attempt = Attempt::Sent;
                Ok(())
            }
            Err(error) => {
                // In particular, ESRCH can mean a naturally exiting child.
                // Only a successful reap may convert uncertainty to terminal.
                if matches!(self.try_reap(), Ok(Some(_))) {
                    Ok(())
                } else {
                    Err(error)
                }
            }
        }
    }
}

struct BindFailure<C> {
    child: C,
    error: io::Error,
}

// Check both sides of fd acquisition. If acquisition or verification fails,
// return the original owned handle; a newly acquired fd is dropped, not used.
fn bind_checked<C, F>(
    mut child: C,
    mut wait: impl FnMut(&mut C) -> io::Result<Option<bool>>,
    open: impl FnOnce(&C) -> io::Result<F>,
) -> Result<(C, Option<F>, Option<bool>), BindFailure<C>> {
    match wait(&mut child) {
        Ok(Some(terminal)) => return Ok((child, None, Some(terminal))),
        Ok(None) => (),
        Err(error) => return Err(BindFailure { child, error }),
    }
    let fd = match open(&child) {
        Ok(fd) => fd,
        Err(error) => return Err(BindFailure { child, error }),
    };
    match wait(&mut child) {
        Ok(Some(terminal)) => Ok((child, None, Some(terminal))),
        Ok(None) => Ok((child, Some(fd), None)),
        Err(error) => Err(BindFailure { child, error }),
    }
}

fn wait_child(child: &mut Child) -> io::Result<Option<bool>> {
    child
        .try_wait()
        .map(|status| status.map(|value| value.success()))
}

fn open_owned_pidfd(child: &Child) -> io::Result<OwnedFd> {
    let pid = libc::pid_t::try_from(child.id())
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| io::Error::other("invalid owned child identity"))?;
    // SAFETY: this PID is derived only from the exclusively owned, checked
    // Child. pidfd_open acquires a kernel reference; it does not signal.
    // bind_checked verifies ownership again before exposing the adapter.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful pidfd_open returns a newly owned int descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) })
}

struct LinuxChild {
    child: Child,
    pidfd: Option<OwnedFd>,
}

impl ChildPrimitive for LinuxChild {
    fn try_reap(&mut self) -> io::Result<Option<bool>> {
        wait_child(&mut self.child)
    }

    fn send(&mut self, signal: StopSignal) -> io::Result<()> {
        let fd = self
            .pidfd
            .as_ref()
            .ok_or_else(|| io::Error::other("owned child pidfd unavailable"))?;
        let signal = match signal {
            StopSignal::Graceful => libc::SIGTERM,
            StopSignal::Force => libc::SIGKILL,
        };
        // SAFETY: the owned descriptor refers to the specific checked child,
        // never a reused numeric PID. Signal and flags are closed constants;
        // null siginfo means kernel-generated signal information.
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0u32,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

/// Attachment failure returns the same Child to its caller. The caller still
/// owns reconciliation and must not drop an active handle on this error.
#[derive(Debug)]
pub struct ChildAttachError {
    pub child: Child,
    pub error: io::Error,
}

/// Stable owned-child transport for WorkerLifecycle/WorkerSupervisor.
/// No process is launched by this adapter and dropping it sends no signal.
pub struct OwnedChild {
    control: ChildControl<LinuxChild>,
}

impl OwnedChild {
    /// Consume an existing child. Refuse unavailable pidfd support instead
    /// of falling back to numeric signalling. Requires exclusive reaping.
    pub fn attach(child: Child) -> Result<Self, ChildAttachError> {
        let (child, pidfd, terminal) =
            bind_checked(child, wait_child, open_owned_pidfd).map_err(|failure| {
                ChildAttachError {
                    child: failure.child,
                    error: failure.error,
                }
            })?;
        Ok(Self {
            control: ChildControl::new(LinuxChild { child, pidfd }, terminal),
        })
    }
}

impl OwnedWorkerHandle for OwnedChild {
    fn try_reap(&mut self) -> io::Result<Option<bool>> {
        self.control.try_reap()
    }
    fn request_graceful_stop(&mut self) -> io::Result<()> {
        self.control.request(StopSignal::Graceful)
    }
    fn force_stop(&mut self) -> io::Result<()> {
        self.control.request(StopSignal::Force)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};

    #[derive(Default)]
    struct State {
        checks: usize,
        signals: Vec<StopSignal>,
        terminal: Option<bool>,
        wait_error: bool,
        signal_error: bool,
    }

    struct Fake(Rc<RefCell<State>>);
    impl ChildPrimitive for Fake {
        fn try_reap(&mut self) -> io::Result<Option<bool>> {
            let mut state = self.0.borrow_mut();
            state.checks += 1;
            if state.wait_error {
                Err(io::Error::other("status unavailable"))
            } else {
                Ok(state.terminal)
            }
        }
        fn send(&mut self, signal: StopSignal) -> io::Result<()> {
            let mut state = self.0.borrow_mut();
            state.signals.push(signal);
            if state.signal_error {
                Err(io::Error::other("uncertain signal"))
            } else {
                Ok(())
            }
        }
    }

    fn fixture() -> (ChildControl<Fake>, Rc<RefCell<State>>) {
        let state = Rc::new(RefCell::new(State::default()));
        (ChildControl::new(Fake(state.clone()), None), state)
    }

    #[test]
    fn before_and_after_pidfd_checks_preserve_original_handle_on_failure() {
        let child = String::from("fictional-owned-child");
        let failure = bind_checked(
            child,
            |_| Ok(None),
            |_| -> io::Result<()> { Err(io::Error::from(io::ErrorKind::Unsupported)) },
        )
        .err()
        .unwrap();
        assert_eq!(failure.child, "fictional-owned-child");
        assert_eq!(failure.error.kind(), io::ErrorKind::Unsupported);

        let mut checks = VecDeque::from([Ok(None), Err(io::Error::other("second check"))]);
        let failure = bind_checked(failure.child, |_| checks.pop_front().unwrap(), |_| Ok(()))
            .err()
            .unwrap();
        assert_eq!(failure.child, "fictional-owned-child");
        assert_eq!(failure.error.to_string(), "second check");
        assert!(checks.is_empty());
    }

    #[test]
    fn live_bind_checks_twice_and_initial_error_cannot_open_fd() {
        let mut checks = 0;
        let (child, fd, terminal) = bind_checked(
            "fictional-child",
            |_| {
                checks += 1;
                Ok(None)
            },
            |owned| {
                assert_eq!(*owned, "fictional-child");
                Ok("fictional-fd")
            },
        )
        .ok()
        .unwrap();
        assert_eq!(
            (child, fd, terminal),
            ("fictional-child", Some("fictional-fd"), None)
        );
        assert_eq!(checks, 2);
        let failure = bind_checked(
            child,
            |_| Err(io::Error::other("no owned status")),
            |_| -> io::Result<()> { panic!("no status proof") },
        )
        .err()
        .unwrap();
        assert_eq!(failure.child, child);
    }

    #[test]
    fn terminal_before_or_during_fd_bind_never_keeps_a_signal_descriptor() {
        let (_, fd, terminal) = bind_checked(
            (),
            |_| Ok(Some(false)),
            |_| -> io::Result<()> { panic!("already reaped") },
        )
        .ok()
        .unwrap();
        assert_eq!((fd, terminal), (None, Some(false)));
        let mut checks = VecDeque::from([Ok(None), Ok(Some(true))]);
        let (_, fd, terminal) = bind_checked((), |_| checks.pop_front().unwrap(), |_| Ok(()))
            .ok()
            .unwrap();
        assert_eq!((fd, terminal), (None, Some(true)));
        assert!(checks.is_empty());
    }

    #[test]
    fn signals_require_live_status_and_ordering_and_are_attempted_once() {
        let (mut child, state) = fixture();
        assert!(child.request(StopSignal::Force).is_err());
        state.borrow_mut().wait_error = true;
        assert!(child.request(StopSignal::Graceful).is_err());
        assert!(state.borrow().signals.is_empty());
        state.borrow_mut().wait_error = false;
        child.request(StopSignal::Graceful).unwrap();
        child.request(StopSignal::Graceful).unwrap();
        child.request(StopSignal::Force).unwrap();
        child.request(StopSignal::Force).unwrap();
        assert!(child.request(StopSignal::Graceful).is_err());
        assert!(state.borrow().signals == [StopSignal::Graceful, StopSignal::Force]);
    }

    #[test]
    fn ambiguous_force_is_not_repeated_or_mistaken_for_completion() {
        let (mut child, state) = fixture();
        child.request(StopSignal::Graceful).unwrap();
        state.borrow_mut().signal_error = true;
        assert!(child.request(StopSignal::Force).is_err());
        assert!(child.request(StopSignal::Force).is_err());
        assert_eq!(child.try_reap().unwrap(), None);
        assert!(state.borrow().signals == [StopSignal::Graceful, StopSignal::Force]);
        state.borrow_mut().terminal = Some(false);
        assert_eq!(child.try_reap().unwrap(), Some(false));
        assert_eq!(state.borrow().signals.len(), 2);
    }

    #[test]
    fn ambiguous_stop_is_not_repeated_and_later_reap_is_cached() {
        let (mut child, state) = fixture();
        state.borrow_mut().signal_error = true;
        assert!(child.request(StopSignal::Graceful).is_err());
        assert!(child.request(StopSignal::Graceful).is_err());
        assert_eq!(state.borrow().signals.len(), 1);
        state.borrow_mut().terminal = Some(false);
        assert!(child.request(StopSignal::Force).is_ok());
        let checks = state.borrow().checks;
        assert_eq!(child.try_reap().unwrap(), Some(false));
        assert_eq!(child.try_reap().unwrap(), Some(false));
        assert_eq!(state.borrow().checks, checks);
        assert_eq!(state.borrow().signals.len(), 1);
    }
}
