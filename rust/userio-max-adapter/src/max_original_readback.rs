//! Actual legacy original CID readback over the selected native session.
//! The caller already owns and persisted the exact original draft claim.
//! Text-only history, a fresh CID, an ambiguous match or an unverified
//! provider ACK cannot settle delivery; this source never submits a send.
use super::{field, number, truthy, ConnectSocket, MaxSession, SessionError, V};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// Existing Connector and provider readback derive a 52-bit nonce from the
/// first 13 hexadecimal digits of SHA-256(draft ID). A returned value is
/// only a candidate, not an accepted store pin or a grant.
pub fn original_cid_for_draft(draft_id: &str) -> Option<u64> {
    if draft_id.is_empty() {
        return None;
    }
    let digest = Sha256::digest(draft_id.as_bytes());
    let first = u64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], 0,
    ]);
    let cid = first >> 12;
    (cid > 0).then_some(cid)
}

fn exact_object(value: &V) -> bool {
    let V::Map(entries) = value else { return false };
    let mut keys = BTreeSet::new();
    entries.iter().all(|(key, _)| {
        if let V::Text(key) = key {
            keys.insert(key.as_str())
        } else {
            false
        }
    })
}
fn plain(row: &V) -> bool {
    ["attaches", "link", "updateTime"]
        .iter()
        .all(|key| !field(row, key).is_some_and(truthy))
}
fn same_sender_and_body(row: &V, own: &str, body: &str) -> bool {
    field(row, "sender")
        .and_then(number)
        .map(|id| id.to_string())
        .as_deref()
        == Some(own)
        && matches!(field(row,"text"),Some(V::Text(value)) if value==body)
}
fn positive_id(value: &V) -> Option<i128> {
    number(value).filter(|id| *id > 0 && *id <= u64::MAX as i128)
}
fn ordinary_message_type(row: &V) -> bool {
    match field(row, "type") {
        None | Some(V::Nil) => true,
        Some(V::Text(typ)) => typ == "USER",
        _ => false,
    }
}

impl<'a, C: ConnectSocket> MaxSession<'a, C> {
    /// Exact draft claim binding. The persisted native ID must be the same
    /// existing deterministic CID before any native provider request.
    /// A readback result still requires the retained same-owner store claim
    /// and durable receipt write by the already-admitted caller.
    pub fn readback_original_draft(
        &mut self,
        peer: i64,
        draft_id: &str,
        pinned_cid: u64,
        body: &str,
        now_ms: i64,
        pages: i64,
    ) -> Result<Option<String>, SessionError> {
        if original_cid_for_draft(draft_id) != Some(pinned_cid) {
            return Err(SessionError::Configuration);
        }
        self.readback_original_cid(peer, pinned_cid, body, now_ms, pages)
    }

    /// The existing readback requires at most two scoped history pages.
    /// History can omit CID; only the exact GET_MESSAGE result can prove it.
    /// The selected client's established personal identity is revalidated by
    /// its existing session connection before every reconnect.
    pub fn readback_original_cid(
        &mut self,
        peer: i64,
        pinned_cid: u64,
        body: &str,
        now_ms: i64,
        pages: i64,
    ) -> Result<Option<String>, SessionError> {
        if pinned_cid == 0 || pinned_cid >= (1u64 << 53) || body.is_empty() || now_ms <= 0 {
            return Err(SessionError::Configuration);
        }
        let own = self.identity.expected_user_id;
        let mut matched = None;
        let mut cursor = None;
        let mut examined = BTreeSet::new();
        for _ in 0..pages.clamp(1, 2) {
            let rows = self.history(peer, 100, cursor.unwrap_or(now_ms))?;
            if rows.len() > 100 {
                return Err(SessionError::Protocol);
            }
            let mut oldest = None::<i64>;
            for row in &rows {
                if !matches!(row, V::Map(_)) {
                    continue;
                }
                // Refuse ambiguous native map keys rather than silently hide a
                // conflicting candidate under a duplicate sender or CID.
                if !exact_object(row) {
                    return Ok(None);
                }
                if let Some(V::Integer(stamp)) = field(row, "time") {
                    if *stamp > 0 {
                        let stamp = i64::try_from(*stamp).map_err(|_| SessionError::Protocol)?;
                        oldest = Some(oldest.map_or(stamp, |prior| prior.min(stamp)));
                    }
                }
                if !same_sender_and_body(row, own, body) || !plain(row) {
                    continue;
                }
                let Some(mid) = field(row, "id").and_then(positive_id) else {
                    continue;
                };
                if !examined.insert(mid) {
                    continue;
                }
                if examined.len() > 8 {
                    return Ok(None);
                }
                let Some(native) = self.get_message(peer, mid)? else {
                    continue;
                };
                if !exact_object(&native) {
                    return Ok(None);
                }
                if field(&native, "id").and_then(positive_id) != Some(mid)
                    || !same_sender_and_body(&native, own, body)
                    || field(&native, "cid").and_then(number) != Some(i128::from(pinned_cid))
                    || !plain(&native)
                    || !ordinary_message_type(&native)
                {
                    continue;
                }
                if matched.replace(mid.to_string()).is_some() {
                    return Ok(None);
                }
            }
            if rows.len() < 100 {
                break;
            }
            let Some(oldest) = oldest else { break };
            if cursor.is_some_and(|prior| oldest >= prior) {
                break;
            }
            cursor = Some(oldest);
        }
        Ok(matched)
    }
}
