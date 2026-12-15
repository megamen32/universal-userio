use std::sync::Arc;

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
