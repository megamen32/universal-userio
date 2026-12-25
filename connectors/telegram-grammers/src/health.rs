//! Account-bound provider health is evidence, not capability discovery.
//! The original verified actor does the read; never create another session.
use crate::lifecycle::Command;
use opentele2_grammers::client::Invoker;
use serde_json::{Value, json};
use std::{sync::{Arc, Mutex}, time::Duration};
use tokio::{runtime::Handle, sync::{mpsc, oneshot}, task::JoinHandle, time::{Instant, MissedTickBehavior}};

const PERIOD: Duration = Duration::from_secs(30);
const BUDGET: Duration = Duration::from_secs(3);
const FRESH: Duration = Duration::from_secs(36);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    status: &'static str,
    reason: &'static str,
}
impl Report {
    const fn healthy() -> Self { Self { status: "healthy", reason: "verified_provider" } }
    const fn degraded(reason: &'static str) -> Self { Self { status: "degraded", reason } }
    const fn unhealthy(reason: &'static str) -> Self { Self { status: "unhealthy", reason } }
    pub(crate) const fn not_configured() -> Self { Self::degraded("verified_owner_not_configured") }
    pub(crate) fn to_json(self, age: Option<Duration>) -> Value {
        json!({"status": self.status, "reason": self.reason, "age_ms": age.map(|value| value.as_millis() as u64)})
    }
}

/// Only exact verified identity is positive proof; a transport/RPC error is
/// not proof that a replacement process is required.
fn verification_result(result: Result<(), &'static str>) -> Report {
    match result {
        Ok(()) => Report::healthy(),
        Err("identity mismatch" | "invalid identity" | "ownership identity mismatch") => Report::unhealthy("identity_mismatch"),
        Err(_) => Report::degraded("provider_unavailable"),
    }
}

pub(crate) async fn probe<I: Invoker>(invoker: &I, expected: i64, owned: bool, deadline: Instant) -> Report {
    if !owned { return Report::unhealthy("identity_mismatch"); }
    match tokio::time::timeout_at(deadline, crate::verify::remote(invoker, expected)).await {
        Ok(result) => verification_result(result),
        Err(_) => Report::degraded("probe_timeout"),
    }
}

async fn request(sender: &mpsc::Sender<Command>) -> Report {
    let deadline = Instant::now() + BUDGET;
    let (reply, receive) = oneshot::channel();
    match sender.try_send(Command::Health(deadline, reply)) {
        Ok(()) => (),
        Err(mpsc::error::TrySendError::Full(_)) => return Report::degraded("queue_busy"),
        Err(mpsc::error::TrySendError::Closed(_)) => return Report::unhealthy("runner_closed"),
    }
    match tokio::time::timeout_at(deadline, receive).await {
        Ok(Ok(report)) => report,
        Ok(Err(_)) if sender.is_closed() => Report::unhealthy("runner_closed"),
        Ok(Err(_)) | Err(_) => Report::degraded("probe_timeout"),
    }
}

#[derive(Clone, Copy)]
struct Snapshot {
    report: Report,
    observed: Instant,
}
fn view_at(snapshot: Option<Snapshot>, now: Instant) -> Value {
    match snapshot {
        None => Report::degraded("probe_pending").to_json(None),
        Some(snapshot) => {
            let age = now.saturating_duration_since(snapshot.observed);
            let report = if age > FRESH { Report::degraded("probe_stale") } else { snapshot.report };
            report.to_json(Some(age))
        }
    }
}

/// Owned by this one server/verified actor generation. One monitor is started
/// lazily by the first authenticated opt-in. HTTP only reads a short snapshot,
/// never waits for the provider or holds the cache lock during native I/O.
pub(crate) struct Monitor {
    sender: mpsc::Sender<Command>,
    runtime: Handle,
    snapshot: Arc<Mutex<Option<Snapshot>>>,
    task: Option<JoinHandle<()>>,
}
impl Monitor {
    pub(crate) fn new(sender: mpsc::Sender<Command>, runtime: Handle) -> Self {
        Self { sender, runtime, snapshot: Arc::new(Mutex::new(None)), task: None }
    }
    pub(crate) fn observe(&mut self) -> Value {
        if self.task.is_none() {
            let sender = self.sender.clone();
            let snapshot = self.snapshot.clone();
            self.task = Some(self.runtime.spawn(async move {
                let mut ticks = tokio::time::interval(PERIOD);
                ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
                loop {
                    ticks.tick().await;
                    let report = request(&sender).await;
                    let Ok(mut state) = snapshot.lock() else { break; };
                    *state = Some(Snapshot { report, observed: Instant::now() });
                }
            }));
        }
        let snapshot = self.snapshot.lock().ok().and_then(|state| *state);
        view_at(snapshot, Instant::now())
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() { task.abort(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_distinguishes_fresh_proof_uncertainty_and_stale_evidence() {
        let now = Instant::now();
        assert_eq!(view_at(None, now)["status"], "degraded");
        for (result, state, reason) in [
            (Ok(()), "healthy", "verified_provider"),
            (Err("identity mismatch"), "unhealthy", "identity_mismatch"),
            (Err("authorization unavailable"), "degraded", "provider_unavailable"),
            (Err("identity unavailable"), "degraded", "provider_unavailable"),
        ] {
            let report=verification_result(result);
            let snapshot=Some(Snapshot { report, observed: now });
            assert_eq!(view_at(snapshot, now)["status"], state);
            assert_eq!(view_at(snapshot, now)["reason"], reason);
            assert_eq!(view_at(snapshot, now+FRESH+Duration::from_millis(1))["reason"], "probe_stale");
        }
    }

    #[tokio::test]
    async fn closed_actor_is_unhealthy_but_busy_actor_and_timeout_are_degraded() {
        let (sender, receiver) = mpsc::channel(1);
        drop(receiver);
        assert_eq!(request(&sender).await, Report::unhealthy("runner_closed"));
        let (sender, mut receiver) = mpsc::channel(1);
        let (reply, _receive) = oneshot::channel();
        assert!(sender.try_send(Command::Stop(reply)).is_ok());
        assert_eq!(request(&sender).await, Report::degraded("queue_busy"));
        let _ = receiver.recv().await;

        let task=tokio::spawn(async move { request(&sender).await });
        // A blocked actor holds but does not answer the one health request.
        let Some(Command::Health(_, reply))=receiver.recv().await else { panic!("health command missing") };
        assert_eq!(task.await.unwrap(), Report::degraded("probe_timeout"));
        assert!(reply.is_closed(), "expired caller may not cause later native health I/O");
    }
}
