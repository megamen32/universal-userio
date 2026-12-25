//! Decide when an idle, verified owner must retire its whole process. No
//! reconnect, second writer, request replay, or provider messages here.
use crate::lifecycle::Command;
use opentele2_grammers::client::Invoker;
use std::{fmt,time::{Duration,Instant}};
use tokio::{sync::{mpsc,oneshot},time::Instant as Deadline};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observation {
    Healthy,
    ProviderUnavailable,
    Timeout,
    QueueBusy,
    ActorClosed,
    ActorFinished,
    IdentityMismatch,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Failure(&'static str);
impl fmt::Display for Failure {
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result { f.write_str(self.0) }
}
impl std::error::Error for Failure {}
impl Failure { pub(crate) fn reason(&self)->&'static str { self.0 } }

pub(crate) const MINIMUM_FAILURE_UPTIME:Duration=Duration::from_secs(120);
/// Pure: an early self-failure waits only the remaining process uptime.
/// A normally long-lived failed process does not incur an additional delay.
pub(crate) fn failure_wait(minimum:Duration,uptime:Duration)->Duration {
    minimum.saturating_sub(uptime)
}
pub(crate) fn failure(result:&Result<(),Box<dyn std::error::Error+Send+Sync>>)->Option<&Failure> {
    result.as_ref().err()?.downcast_ref::<Failure>()
}

#[derive(Clone, Copy)]
struct Policy {
    period:Duration,
    budget:Duration,
    maximum_pause:Duration,
    minimum_silence:Duration,
}
impl Policy {
    fn production()->Self {
        Self { period:Duration::from_secs(60), budget:Duration::from_secs(3),
            maximum_pause:Duration::from_secs(180), minimum_silence:Duration::from_secs(120) }
    }
    fn fixture()->Self {
        Self { period:Duration::from_millis(100), budget:Duration::from_millis(60),
            maximum_pause:Duration::from_millis(200), minimum_silence:Duration::from_millis(200) }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct State {
    next:Instant,
    first_failure:Option<Instant>,
    consecutive:u32,
}
impl State {
    fn new(policy:Policy,now:Instant)->Self { Self { next:now+policy.period,first_failure:None,consecutive:0 } }
}

/// Pure: uncertainty is not an immediate restart. A busy queue cannot prove
/// provider silence. Three separated failures and a minimum elapsed interval
/// are required; successful native proof clears the failure streak.
fn decide(state:State,policy:Policy,now:Instant,idle:bool,observation:Observation)
    ->(State,Option<Failure>) {
    if !idle { return (state,None); }
    match observation {
        Observation::ActorFinished => return (state,Some(Failure("verified_actor_finished"))),
        Observation::IdentityMismatch => return (state,Some(Failure("verified_identity_mismatch"))),
        Observation::Healthy | Observation::QueueBusy => return (State::new(policy,now),None),
        _=>(),
    }
    let first=state.first_failure.unwrap_or(now);
    let failures=state.consecutive.saturating_add(1);
    let pause=policy.period.saturating_mul(1u32 << failures.saturating_sub(1).min(8)).min(policy.maximum_pause);
    let next=State { next:now+pause,first_failure:Some(first),consecutive:failures };
    let sustained=failures>=3 && now.saturating_duration_since(first)>=policy.minimum_silence;
    (next,sustained.then_some(Failure("provider_sustained_unavailable")))
}

pub(crate) struct Watch { policy:Policy,state:State }
impl Watch {
    pub(crate) fn new(fixture:bool,now:Instant)->Self {
        let policy=if fixture { Policy::fixture() } else { Policy::production() };
        Self { policy,state:State::new(policy,now) }
    }
    pub(crate) fn due(&self,idle:bool,now:Instant)->bool { idle && now>=self.state.next }
    pub(crate) fn budget(&self)->Duration { self.policy.budget }
    pub(crate) fn observe(&mut self,observation:Observation,idle:bool,now:Instant)->Result<(),Failure> {
        let (state,failure)=decide(self.state,self.policy,now,idle,observation);
        self.state=state;
        failure.map_or(Ok(()),Err)
    }
}

/// Explicit admission boundary of this synchronous HTTP server. The handle
/// includes native admission, durable receipt or UNKNOWN, and HTTP response.
/// No health exit can interrupt that scope. Drop also restores idle if the
/// handler unwinds; an unwind itself is not a success receipt.
pub(crate) struct AdmissionFence { active:bool }
struct Handling<'a>(&'a mut bool);
impl Drop for Handling<'_> { fn drop(&mut self) { *self.0=false; } }
impl AdmissionFence {
    pub(crate) fn new()->Self { Self { active:false } }
    pub(crate) fn idle(&self)->bool { !self.active }
    pub(crate) fn handle(&mut self,handler:impl FnOnce()) {
        assert!(!self.active);
        self.active=true;
        let _handling=Handling(&mut self.active);
        handler();
    }
}

/// Use the already verified account actor. This only reads provider state
/// and self identity; no chat reads, acknowledgements, mutations or new session.
pub(crate) async fn probe<I:Invoker>(invoker:&I,expected:i64,owned:bool,deadline:Deadline)->Observation {
    if !owned { return Observation::IdentityMismatch; }
    match tokio::time::timeout_at(deadline,crate::verify::remote(invoker,expected)).await {
        Ok(Ok(()))=>Observation::Healthy,
        Ok(Err("identity mismatch"|"invalid identity"|"ownership identity mismatch"))=>Observation::IdentityMismatch,
        Ok(Err(_))=>Observation::ProviderUnavailable,
        Err(_)=>Observation::Timeout,
    }
}

pub(crate) async fn request(sender:&mpsc::Sender<Command>,budget:Duration)->Observation {
    let deadline=Deadline::now()+budget;
    let (reply,receive)=oneshot::channel();
    match sender.try_send(Command::WatchdogProbe(deadline,reply)) {
        Ok(())=>(),
        Err(mpsc::error::TrySendError::Full(_))=>return Observation::QueueBusy,
        Err(mpsc::error::TrySendError::Closed(_))=>return Observation::ActorClosed,
    }
    match tokio::time::timeout_at(deadline,receive).await {
        Ok(Ok(observed))=>observed,
        Ok(Err(_)) if sender.is_closed()=>Observation::ActorClosed,
        Ok(Err(_))|Err(_)=>Observation::Timeout,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_idle_actual_completion_or_sustained_failures_retire() {
        let start=Instant::now(); let policy=Policy::production();
        let initial=State::new(policy,start);
        // In-flight writes are never stopped even if the actor is known dead.
        for observation in [Observation::ActorFinished,Observation::IdentityMismatch,Observation::Timeout] {
            assert_eq!(decide(initial,policy,start,false,observation),(initial,None));
        }
        assert_eq!(decide(initial,policy,start,true,Observation::ActorFinished).1,Some(Failure("verified_actor_finished")));
        let (one,fail)=decide(initial,policy,start,true,Observation::Timeout);
        assert!(fail.is_none() && one.next==start+policy.period);
        let (two,fail)=decide(one,policy,one.next,true,Observation::ProviderUnavailable);
        assert!(fail.is_none() && two.next==one.next+policy.period*2);
        assert_eq!(decide(two,policy,two.next,true,Observation::Timeout).1,Some(Failure("provider_sustained_unavailable")));
        // Even multiple immediate failures cannot bypass minimum silence.
        assert!(decide(two,policy,one.next,true,Observation::Timeout).1.is_none());
        for observation in [Observation::Healthy,Observation::QueueBusy] {
            let (reset,fail)=decide(two,policy,two.next,true,observation);
            assert!(fail.is_none() && reset.consecutive==0 && reset.first_failure.is_none());
        }
    }
    #[test]
    fn early_failures_cannot_exhaust_the_existing_supervisor_sliding_window() {
        let minimum=MINIMUM_FAILURE_UPTIME;
        assert_eq!(failure_wait(minimum,Duration::ZERO),minimum);
        assert_eq!(failure_wait(minimum,Duration::from_secs(119)),Duration::from_secs(1));
        assert_eq!(failure_wait(minimum,minimum),Duration::ZERO);
        assert_eq!(failure_wait(minimum,Duration::from_secs(240)),Duration::ZERO);
        // Exact supervisor policy: old starts are pruned only when strictly
        // earlier than now-300 s; after a child exits it sleeps 3 s before
        // the next start. Test repeated immediate initial failures mixed
        // with slower failures and include the boundary of the window.
        let mut starts=vec![Duration::ZERO];
        for failed_in in [0,1,10,0,119,0,120,240,1,0,0,0] {
            let uptime=Duration::from_secs(failed_in);
            let now=*starts.last().unwrap()+uptime+failure_wait(minimum,uptime)+Duration::from_secs(3);
            starts.push(now);
            let lower=now.saturating_sub(Duration::from_secs(300));
            let recent=starts.iter().filter(|start| **start>=lower && **start<=now).count();
            assert!(recent<5,"would trip supervisor five-start storm guard");
        }
    }
    #[tokio::test]
    async fn queue_busy_closed_and_timeout_are_distinct() {
        let (sender,receiver)=mpsc::channel(1); drop(receiver);
        let budget=Duration::from_millis(20);
        assert_eq!(request(&sender,budget).await,Observation::ActorClosed);
        let (sender,mut receiver)=mpsc::channel(1);
        let (reply,_receive)=oneshot::channel();
        assert!(sender.try_send(Command::Stop(reply)).is_ok());
        assert_eq!(request(&sender,budget).await,Observation::QueueBusy);
        let _=receiver.recv().await;
        let request_task=tokio::spawn(async move { request(&sender,budget).await });
        let Some(Command::WatchdogProbe(_,reply))=receiver.recv().await else {panic!("probe missing")};
        assert_eq!(request_task.await.unwrap(),Observation::Timeout);
        assert!(reply.is_closed(),"expired queued probe must not later invoke provider");
    }
}
