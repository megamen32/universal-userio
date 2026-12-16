use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::path::Path;
use crate::candidate::{Candidate, BoundCandidate};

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
    /// Fixture completion for the enrollment HTTP test mode (see Candidate::commit_fixture).
    pub(crate) async fn commit_fixture(self) -> Result<std::path::PathBuf, &'static str> { self._candidate.commit_fixture().await }

    #[cfg(test)]
    pub(crate) fn into_test_candidate(self) -> Candidate { self._candidate }

    pub(crate) fn bind(self, profile: opentele2_core::api::ApiProfile) -> Result<AnsweredBoundCandidate, &'static str> {
        Ok(AnsweredBoundCandidate(self._candidate.bind(profile)?))
    }
}


pub(crate) struct AnsweredBoundCandidate(BoundCandidate);
pub(crate) struct VerifiedCandidate(Candidate);
impl VerifiedCandidate {
    pub(crate) fn commit(self) -> Result<std::path::PathBuf, &'static str> {
        self.0.commit_verified()
    }
}

impl AnsweredBoundCandidate {
    pub(crate) async fn verify(self) -> Result<VerifiedCandidate, &'static str> {
        Ok(VerifiedCandidate(self.0.verify_identity().await?))
    }
    /// Real guarded bot sign-in and promotion (network at runtime; tested with mocks).
    pub(crate) async fn authenticate_bot(self, token: String) -> Result<(), &'static str> {
        self.0.authenticate_bot(token).await
    }
    /// Starts the guarded QR login; the task promotes the session by itself.
    pub(crate) fn authenticate_qr(self, published: Arc<Mutex<Option<String>>>, cancelled: Arc<AtomicBool>)
        -> tokio::task::JoinHandle<Result<(), &'static str>> {
        tokio::spawn(self.0.authenticate_qr(published, cancelled))
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test(flavor="current_thread")]
    async fn answered_bound_candidate_retains_ownership_without_network() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut pending = GuardedEnrollment::begin(root.path(), "telegram:123", 0, 60).await.unwrap();
        let challenge = pending.challenge();
        let answer = pending.answer("telegram:123", &challenge, 1).unwrap();
        let profile = opentele2_core::api::ApiProfile { api_id:1, api_hash:"synthetic".into(), device_model:"test".into(), system_version:"test".into(), app_version:"test".into(), lang_code:"en".into(), system_lang_code:"en".into(), lang_pack:String::new() };
        let bound = answer.bind(profile).unwrap();
        assert!(Candidate::create(root.path(), "telegram:123").await.is_err());
        drop(bound);
        assert!(Candidate::create(root.path(), "telegram:123").await.is_ok());
    }
}
