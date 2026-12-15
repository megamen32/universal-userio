//! Unwired local handover primitive; callers supply already-authorized lifecycle operations.

pub enum Outcome { Candidate, RolledBack, Unavailable }
pub enum StartFailure { Stopped, Unknown }

pub fn transition<T>(slot: &mut Option<T>, stop: impl FnOnce(T) -> Result<(), ()>,
    candidate: impl FnOnce() -> Result<T, StartFailure>, restore: impl FnOnce() -> Result<T, ()>) -> Outcome {
    let Some(old) = slot.take() else { return Outcome::Unavailable };
    if stop(old).is_err() { return Outcome::Unavailable; }
    match candidate() {
        Ok(owner) => { *slot = Some(owner); Outcome::Candidate }
        Err(StartFailure::Unknown) => Outcome::Unavailable,
        Err(StartFailure::Stopped) => match restore() {
            Ok(owner) => { *slot = Some(owner); Outcome::RolledBack }
            Err(()) => Outcome::Unavailable,
        },
    }
}

pub fn admit<T>(owner:T, expected_id:&str, read:impl FnOnce(&T)->Option<serde_json::Value>, stop:impl FnOnce(T)->Result<(),()>) -> Result<T,StartFailure> {
    let valid=read(&owner).is_some_and(|v| v["version"]==1 && v["request_id"]=="admission" && v["ok"]==true && v["result"]["message"]["message_id"]==expected_id && v["result"]["message"]["body"].is_string());
    if valid { Ok(owner) } else {
        match stop(owner) { Ok(())=>Err(StartFailure::Stopped), Err(())=>Err(StartFailure::Unknown) }
    }
}

pub fn transition_scoped<T>(slot:&mut Option<T>, stop:impl Fn(T)->Result<(),()> + Copy,
    start:impl FnOnce()->Result<T,StartFailure>, read:impl FnOnce(&T)->Option<serde_json::Value>,
    expected_id:&str, restore:impl FnOnce()->Result<T,()>) -> Outcome {
    transition(slot,stop,|| admit(start()?,expected_id,read,stop),restore)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_stop_never_starts_another_owner() {
        let mut owner=Some(1);
        let result=transition(&mut owner, |_| Err(()), || panic!("candidate started"), || panic!("rollback started"));
        assert!(matches!(result, Outcome::Unavailable));
        assert!(owner.is_none());
    }
    #[test]
    fn failed_candidate_and_restore_are_unavailable() {
        let mut owner=Some(1);
        let result=transition(&mut owner, |_| Ok(()), || Err(StartFailure::Stopped), || Err(()));
        assert!(matches!(result, Outcome::Unavailable));
        assert!(owner.is_none());
    }
    #[test]
    fn unknown_candidate_exit_never_restores_old() {
        let mut owner=Some(1);
        let result=transition(&mut owner, |_| Ok(()), || Err(StartFailure::Unknown), || panic!("rollback started"));
        assert!(matches!(result, Outcome::Unavailable));
    }
}
