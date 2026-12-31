//! Per-gateway admission/drain counters used by the existing voice callbacks.
//! Listener identity, prepared-call membership, question routing and actual
//! media effects stay with the original controller; this is not call auth.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VoiceLifecycleError {
    UnsupportedAction,
    CounterInvariant,
}

pub type VoiceLifecycleStatus = (bool, u64, u64, u64, bool);

#[derive(Default)]
pub struct VoiceGatewayLifecycle {
    draining: bool,
    admissions: u64,
    audio: u64,
    failed: bool,
}

impl VoiceGatewayLifecycle {
    pub fn draining(&self) -> bool {
        self.draining
    }
    pub fn active_admissions(&self) -> u64 {
        self.admissions
    }
    pub fn active_audio(&self) -> u64 {
        self.audio
    }

    pub fn maintenance(
        &mut self,
        action: &str,
        prepared: u64,
    ) -> Result<VoiceLifecycleStatus, VoiceLifecycleError> {
        self.ensure_valid()?;
        match action {
            "drain" => self.draining = true,
            "open" => self.draining = false,
            "status" => {}
            _ => return Err(VoiceLifecycleError::UnsupportedAction),
        }
        Ok((
            self.draining,
            self.admissions,
            self.audio,
            prepared,
            self.draining && self.admissions == 0 && self.audio == 0 && prepared == 0,
        ))
    }

    pub fn begin_admission(&mut self) -> Result<bool, VoiceLifecycleError> {
        self.ensure_valid()?;
        if self.draining {
            return Ok(false);
        }
        Self::increment(&mut self.admissions, &mut self.failed)?;
        Ok(true)
    }

    pub fn end_admission(&mut self) -> Result<(), VoiceLifecycleError> {
        self.ensure_valid()?;
        Self::decrement(&mut self.admissions, &mut self.failed)
    }

    pub fn begin_audio(&mut self) -> Result<(), VoiceLifecycleError> {
        self.ensure_valid()?;
        Self::increment(&mut self.audio, &mut self.failed)
    }

    pub fn end_audio(&mut self) -> Result<(), VoiceLifecycleError> {
        self.ensure_valid()?;
        Self::decrement(&mut self.audio, &mut self.failed)
    }

    /// The caller checks actual membership in its existing prepared map.
    /// This gate only preserves the legacy drain behavior, never authorizes
    /// unknown calls or determines their identity.
    pub fn allows_audio(&self, prepared: bool) -> bool {
        !self.failed && (!self.draining || prepared)
    }

    fn ensure_valid(&self) -> Result<(), VoiceLifecycleError> {
        if self.failed {
            Err(VoiceLifecycleError::CounterInvariant)
        } else {
            Ok(())
        }
    }

    fn increment(count: &mut u64, failed: &mut bool) -> Result<(), VoiceLifecycleError> {
        *count = count.checked_add(1).ok_or_else(|| {
            *failed = true;
            VoiceLifecycleError::CounterInvariant
        })?;
        Ok(())
    }

    fn decrement(count: &mut u64, failed: &mut bool) -> Result<(), VoiceLifecycleError> {
        *count = count.checked_sub(1).ok_or_else(|| {
            *failed = true;
            VoiceLifecycleError::CounterInvariant
        })?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "voice_gateway_lifecycle_tests.rs"]
mod tests;
