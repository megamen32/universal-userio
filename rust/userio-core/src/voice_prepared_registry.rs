//! Own prepared entries and their one-consume lifecycle. Metadata is the
//! original producer's retained value, not caller/owner admission. Never
//! render it or opaque prepared speech/context in logs.
use std::collections::HashMap;

const PREPARED_TTL: f64 = 300.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PreparedRegistryError {
    InvalidCallId,
    InvalidClock,
    InvalidMetadata,
    ChangedBinding,
    InvalidOriginWatch,
}

pub struct PreparedPeer {
    pub account_ref: String,
    pub peer_ref: String,
    pub peer_label: String,
}

#[derive(PartialEq, Eq)]
pub struct PreparedRoute {
    pub session_id: Option<String>,
    pub session_harness: Option<String>,
    pub call_mode: Option<String>,
    pub voice_transport: Option<String>,
    pub voice_target: Option<String>,
    pub host_answered_incoming: bool,
    pub matrix_inbound_transport: bool,
    pub context_fingerprint: String,
}

pub struct PreparedCallMetadata {
    pub created_at: f64,
    pub peer: PreparedPeer,
    pub route: PreparedRoute,
}

pub struct PreparedEntry<T> {
    pub metadata: PreparedCallMetadata,
    pub payload: T,
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OriginPoll { Waiting=0, Consumed=1, Failed=2 }

struct OriginWatch {
    remaining: u8,
    status: OriginPoll,
}

pub struct PreparedCallRegistry<T> {
    entries: HashMap<String, PreparedEntry<T>>,
    origins: HashMap<String,OriginWatch>,
}

fn canonical_call_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, ch)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                ch == b'-'
            } else {
                ch.is_ascii_digit() || matches!(ch, b'a'..=b'f')
            }
        })
}

impl<T> PreparedCallRegistry<T> {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            origins: HashMap::new(),
        }
    }

    /// The current Matrix/Telegram connector may refine the three peer
    /// fields of its existing entry. It cannot change the call/session/
    /// route or refresh the creation time. No account is authorized here.
    pub fn put(
        &mut self,
        call_id: String,
        metadata: PreparedCallMetadata,
        payload: T,
    ) -> Result<(), PreparedRegistryError> {
        if !canonical_call_id(&call_id) {
            return Err(PreparedRegistryError::InvalidCallId);
        }
        if !metadata.created_at.is_finite() {
            return Err(PreparedRegistryError::InvalidClock);
        }
        if metadata.route.context_fingerprint.len() != 64
            || !metadata
                .route
                .context_fingerprint
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(PreparedRegistryError::InvalidMetadata);
        }
        if self.origins.contains_key(&call_id) && !self.entries.contains_key(&call_id) {
            return Err(PreparedRegistryError::ChangedBinding);
        }
        if let Some(previous) = self.entries.get(&call_id) {
            if previous.metadata.created_at != metadata.created_at
                || previous.metadata.route != metadata.route
            {
                return Err(PreparedRegistryError::ChangedBinding);
            }
        }
        self.entries
            .insert(call_id, PreparedEntry { metadata, payload });
        Ok(())
    }

    pub fn get(&self, call_id: &str) -> Option<&PreparedEntry<T>> {
        self.entries.get(call_id)
    }

    pub fn pop(&mut self, call_id: &str) -> Option<PreparedEntry<T>> {
        self.entries.remove(call_id)
    }

    /// Only the existing AudioSocket consumer may record attachment. Generic
    /// removal/pruning is not delivery evidence.
    pub fn consume(&mut self, call_id: &str) -> Option<PreparedEntry<T>> {
        let entry=self.entries.remove(call_id)?;
        if let Some(watch)=self.origins.get_mut(call_id) {
            if watch.status==OriginPoll::Waiting {
                watch.status=OriginPoll::Consumed;
            }
        }
        Some(entry)
    }

    pub fn begin_origin(&mut self,call_id:&str)->Result<(),PreparedRegistryError> {
        if !self.entries.contains_key(call_id) || self.origins.contains_key(call_id) {
            return Err(PreparedRegistryError::InvalidOriginWatch);
        }
        self.origins.insert(call_id.to_owned(),OriginWatch { remaining:70, status:OriginPoll::Waiting });
        Ok(())
    }

    pub fn poll_origin(&mut self,call_id:&str)->Result<OriginPoll,PreparedRegistryError> {
        let watch=self.origins.get_mut(call_id).ok_or(PreparedRegistryError::InvalidOriginWatch)?;
        if watch.status!=OriginPoll::Waiting {
            return Ok(watch.status);
        }
        if !self.entries.contains_key(call_id) || watch.remaining==0 {
            watch.status=OriginPoll::Failed;
            return Ok(OriginPoll::Failed);
        }
        watch.remaining-=1;
        Ok(OriginPoll::Waiting)
    }

    pub fn end_origin(&mut self,call_id:&str)->Result<(),PreparedRegistryError> {
        self.origins.remove(call_id).map(|_|()).ok_or(PreparedRegistryError::InvalidOriginWatch)
    }

    pub fn contains(&self, call_id: &str) -> bool {
        self.entries.contains_key(call_id)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Legacy pruning occurs only when the actual preparation caller asks.
    /// Strict cutoff preserves entries created exactly 300 seconds earlier.
    pub fn prune(&mut self, now: f64) -> Result<usize, PreparedRegistryError> {
        if !now.is_finite() {
            return Err(PreparedRegistryError::InvalidClock);
        }
        let before = self.entries.len();
        self.entries
            .retain(|_, entry| entry.metadata.created_at >= now - PREPARED_TTL);
        Ok(before - self.entries.len())
    }
}

impl<T> Default for PreparedCallRegistry<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "voice_prepared_registry_tests.rs"]
mod tests;
