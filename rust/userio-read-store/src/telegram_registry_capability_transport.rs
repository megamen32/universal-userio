//! Fixed GET effect sequencing for the existing configured Telegram registry.
//! The caller owns current owner/account/token proof and the native HTTP agent;
//! this module cannot construct a credential, route or capability grant.
use std::time::Duration;

pub(super) struct FixedCapabilityGet {
    pub(super) url: String,
    pub(super) method: &'static str,
    pub(super) content_type: &'static str,
    pub(super) timeout: Duration,
}

pub(super) fn read_capability_once<T, E>(
    base: &str,
    mut check: impl FnMut() -> Result<(), E>,
    transfer: impl FnOnce(FixedCapabilityGet) -> T,
) -> Result<T, E> {
    check()?;
    let observation = transfer(FixedCapabilityGet {
        url: format!("{base}/v1/capabilities"),
        method: "GET",
        content_type: "application/json",
        timeout: Duration::from_secs(5),
    });
    check()?;
    Ok(observation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[test]
    fn exact_configured_get_once_with_pre_and_post_proof() {
        let trace = RefCell::new(Vec::new());
        let observed = read_capability_once(
            "https://fixture.invalid/base",
            || {
                trace.borrow_mut().push("proof");
                Ok::<_, &str>(())
            },
            |req| {
                trace.borrow_mut().push("get");
                assert_eq!(req.url, "https://fixture.invalid/base/v1/capabilities");
                assert_eq!(req.method, "GET");
                assert_eq!(req.content_type, "application/json");
                assert_eq!(req.timeout, Duration::from_secs(5));
                ("history_page", true)
            },
        )
        .unwrap();
        assert_eq!(observed, ("history_page", true));
        assert_eq!(*trace.borrow(), vec!["proof", "get", "proof"]);
    }

    #[test]
    fn foreign_or_stale_precondition_never_dispatches() {
        let count = Cell::new(0);
        let got = read_capability_once(
            "https://fixture.invalid",
            || Err("foreign"),
            |_| {
                count.set(count.get() + 1);
                true
            },
        );
        assert_eq!(got, Err("foreign"));
        assert_eq!(count.get(), 0);
    }

    #[test]
    fn stale_postcondition_discards_observation_and_never_replays() {
        let proofs = Cell::new(0);
        let calls = Cell::new(0);
        let got = read_capability_once(
            "http://fixture.invalid:8123/base",
            || {
                proofs.set(proofs.get() + 1);
                if proofs.get() == 1 {
                    Ok(())
                } else {
                    Err("changed")
                }
            },
            |_| {
                calls.set(calls.get() + 1);
                true
            },
        );
        assert_eq!(got, Err("changed"));
        assert_eq!(calls.get(), 1);
        assert_eq!(proofs.get(), 2);
    }

    #[test]
    fn provider_refusal_is_retained_once_without_reissue() {
        let proofs = Cell::new(0);
        let calls = Cell::new(0);
        let observed = read_capability_once(
            "https://fixture.invalid",
            || {
                proofs.set(proofs.get() + 1);
                Ok::<_, ()>(())
            },
            |_| {
                calls.set(calls.get() + 1);
                Err::<bool, _>("forbidden")
            },
        )
        .unwrap();
        assert_eq!(observed, Err("forbidden"));
        assert_eq!(calls.get(), 1);
        assert_eq!(proofs.get(), 2);
    }
}
