//! Unwired local handover primitive; callers supply already-authorized lifecycle operations.

pub enum Outcome { Candidate, RolledBack, Unavailable }

pub fn transition<T>(slot: &mut Option<T>, stop: impl FnOnce(T) -> Result<(), ()>,
    candidate: impl FnOnce() -> Result<T, ()>, restore: impl FnOnce() -> Result<T, ()>) -> Outcome {
    let Some(old) = slot.take() else { return Outcome::Unavailable };
    if stop(old).is_err() { return Outcome::Unavailable; }
    match candidate() {
        Ok(owner) => { *slot = Some(owner); Outcome::Candidate }
        Err(()) => match restore() {
            Ok(owner) => { *slot = Some(owner); Outcome::RolledBack }
            Err(()) => Outcome::Unavailable,
        },
    }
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
        let result=transition(&mut owner, |_| Ok(()), || Err(()), || Err(()));
        assert!(matches!(result, Outcome::Unavailable));
        assert!(owner.is_none());
    }
}
