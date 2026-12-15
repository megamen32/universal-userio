use std::sync::Arc;
use std::path::Path;
use crate::candidate::Candidate;

/// An opaque identity for a pending challenge, not a credential.
#[derive(Clone)]
pub struct Challenge(Arc<()>);

pub struct Enrollment {
    account: String,
    challenge: Challenge,
    deadline: u64,
    pending: bool,
}

/// A matched challenge only; this does not attest identity or authorize publication.
pub struct AnsweredChallenge {
    account: String,
}

impl AnsweredChallenge {
    pub fn account(&self) -> &str { &self.account }
}

impl Enrollment {
    pub fn begin(account: &str, now: u64, lifetime: u64) -> Result<Self, &'static str> {
        if account.is_empty() || lifetime == 0 { return Err("invalid challenge"); }
        let deadline = now.checked_add(lifetime).ok_or("invalid deadline")?;
        Ok(Self { account: account.to_owned(), challenge: Challenge(Arc::new(())), deadline, pending: true })
    }

    pub fn challenge(&self) -> Challenge { self.challenge.clone() }

    pub fn cancel(&mut self) { self.pending = false; }

    pub fn answer(&mut self, account: &str, challenge: &Challenge, now: u64) -> Result<AnsweredChallenge, &'static str> {
        if now >= self.deadline { self.pending = false; }
        if !self.pending || account != self.account || !Arc::ptr_eq(&self.challenge.0, &challenge.0) {
            return Err("challenge rejected");
        }
        self.pending = false;
        Ok(AnsweredChallenge { account: self.account.clone() })
    }
}

/// Owns the original candidate until cancellation or the answered flow is dropped.
pub struct GuardedEnrollment {
    pending: Enrollment,
    candidate: Option<Candidate>,
}

pub struct GuardedAnswer {
    _candidate: Candidate,
    answer: AnsweredChallenge,
}

impl GuardedAnswer {
    pub fn account(&self) -> &str { self.answer.account() }
}

impl GuardedEnrollment {
    pub async fn begin(directory: &Path, account: &str, now: u64, lifetime: u64) -> Result<Self, &'static str> {
        let pending = Enrollment::begin(account, now, lifetime)?;
        let candidate = Candidate::create(directory, account).await?;
        Ok(Self { pending, candidate: Some(candidate) })
    }

    pub fn challenge(&self) -> Challenge { self.pending.challenge() }

    pub fn cancel(&mut self) {
        self.pending.cancel();
        self.candidate.take();
    }

    pub fn answer(&mut self, account: &str, challenge: &Challenge, now: u64) -> Result<GuardedAnswer, &'static str> {
        let answer = match self.pending.answer(account, challenge, now) {
            Ok(answer) => answer,
            Err(error) => {
                if now >= self.pending.deadline { self.candidate.take(); }
                return Err(error);
            }
        };
        let candidate = self.candidate.take().ok_or("candidate unavailable")?;
        Ok(GuardedAnswer { _candidate: candidate, answer })
    }
}
