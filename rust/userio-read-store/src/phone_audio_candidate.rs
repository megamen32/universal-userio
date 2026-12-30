//! Private read-only pre-effect for the existing phone-history enrichment.
//! This identifies current recording candidates, never recording availability.
//! Legacy conversation lifecycle (draft expiry) and trusted archive verification
//! remain mandatory; this cannot implement PhoneHistoryEffects or return 200.

use crate::{
    call_audio_projection::eligible_message, AdmittedOwner, ConversationIdentity, ReadStore,
};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AudioCandidate {
    NotRecordingCandidate,
    ArchiveVerificationRequired,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PhoneAudioCandidate {
    pub(crate) message_id: String,
    pub(crate) candidate: AudioCandidate,
}

#[derive(Debug)]
pub(crate) struct PhoneAudioCandidateError;

impl ReadStore {
    /// Compare the already-admitted canonical phone scope and exact page
    /// coordinates with live local rows in one read snapshot. No alias fallback
    /// beyond the existing owner identity lookup; no files or provider calls.
    pub(crate) fn phone_audio_candidates(
        &self,
        owner: &AdmittedOwner<'_>,
        original_id: &str,
        expected: &ConversationIdentity,
        messages: &[Value],
    ) -> Result<Vec<PhoneAudioCandidate>, PhoneAudioCandidateError> {
        if original_id.is_empty()
            || expected.id.is_empty()
            || expected.source != "phone"
            || expected.account_ref.is_empty()
            || expected.peer_id.is_empty()
            || messages.len() > 100
        {
            return Err(PhoneAudioCandidateError);
        }
        let snapshot = self
            .connection
            .unchecked_transaction()
            .map_err(|_| PhoneAudioCandidateError)?;
        let identity = self
            .conversation_identity(owner, original_id)
            .map_err(|_| PhoneAudioCandidateError)?
            .ok_or(PhoneAudioCandidateError)?;
        if &identity != expected {
            return Err(PhoneAudioCandidateError);
        }
        let mut seen = HashSet::new();
        let mut result = Vec::with_capacity(messages.len());
        {
            let mut statement = snapshot
                .prepare(
                    "SELECT sender,body,direction,received_at FROM messages
                 WHERE user_id=?1 AND conversation_id=?2 AND source='phone'
                   AND message_id=?3 AND deleted_at IS NULL",
                )
                .map_err(|_| PhoneAudioCandidateError)?;
            for page in messages {
                let id = page["message_id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or(PhoneAudioCandidateError)?;
                let received = page["received_at"]
                    .as_f64()
                    .filter(|n| n.is_finite())
                    .ok_or(PhoneAudioCandidateError)?;
                if page["source"].as_str() != Some("phone") || !seen.insert(id) {
                    return Err(PhoneAudioCandidateError);
                }
                let stored = statement
                    .query_row(params![owner.user_id(), identity.id, id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, f64>(3)?,
                        ))
                    })
                    .optional()
                    .map_err(|_| PhoneAudioCandidateError)?
                    .ok_or(PhoneAudioCandidateError)?;
                if page["sender"].as_str() != Some(stored.0.as_str())
                    || page["body"].as_str() != Some(stored.1.as_str())
                    || page["direction"].as_str() != Some(stored.2.as_str())
                    || !stored.3.is_finite()
                    || stored.3 != received
                {
                    return Err(PhoneAudioCandidateError);
                }
                result.push(PhoneAudioCandidate {
                    message_id: id.into(),
                    candidate: if eligible_message("phone", page) {
                        AudioCandidate::ArchiveVerificationRequired
                    } else {
                        AudioCandidate::NotRecordingCandidate
                    },
                });
            }
        }
        snapshot.commit().map_err(|_| PhoneAudioCandidateError)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use serde_json::json;

    fn fixture() -> (ReadStore, Vec<Value>) {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,PRIMARY KEY(user_id,id));
             CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
             CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,
               sender TEXT,body TEXT,direction TEXT,received_at REAL,deleted_at REAL,
               PRIMARY KEY(user_id,source,message_id));
             INSERT INTO conversations VALUES
               ('fixture-owner','canonical','phone','fixture-account','fixture-peer'),
               ('foreign-owner','canonical','phone','foreign-account','foreign-peer');
             INSERT INTO phone_conversation_aliases VALUES
               ('fixture-owner','alias','canonical'),('foreign-owner','alias','canonical');"
        ).unwrap();
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../tests/fixtures/phone_audio_candidate.json"))
                .unwrap();
        let mut pages = Vec::new();
        for case in cases {
            let item = case["message"].clone();
            db.execute(
                "INSERT INTO messages VALUES (?,?,?,?,?,?,?,?,NULL)",
                params![
                    "fixture-owner",
                    "canonical",
                    "phone",
                    item["message_id"].as_str().unwrap(),
                    item["sender"].as_str().unwrap(),
                    item["body"].as_str().unwrap(),
                    item["direction"].as_str().unwrap(),
                    item["received_at"].as_f64().unwrap()
                ],
            )
            .unwrap();
            pages.push(case);
        }
        db.execute_batch("INSERT INTO messages VALUES
            ('foreign-owner','canonical','phone','finish','foreign','foreign','system',99,NULL),
            ('fixture-owner','canonical','phone','deleted','fixture','Звонок завершён','system',6,7);
            PRAGMA query_only=ON;").unwrap();
        (ReadStore { connection: db }, pages)
    }
    fn identity() -> ConversationIdentity {
        ConversationIdentity {
            id: "canonical".into(),
            source: "phone".into(),
            account_ref: "fixture-account".into(),
            peer_id: "fixture-peer".into(),
        }
    }
    #[test]
    fn actual_owner_alias_and_live_message_candidates_equal_legacy_selection() {
        let (store, cases) = fixture();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let pages: Vec<_> = cases.iter().map(|c| c["message"].clone()).collect();
        let got = store
            .phone_audio_candidates(&owner, "alias", &identity(), &pages)
            .unwrap();
        for (candidate, case) in got.iter().zip(cases) {
            assert_eq!(
                candidate.message_id,
                case["message"]["message_id"].as_str().unwrap()
            );
            assert_eq!(
                candidate.candidate == AudioCandidate::ArchiveVerificationRequired,
                case["archive_candidate"].as_bool().unwrap()
            );
        }
    }
    #[test]
    fn scope_stale_foreign_deleted_and_missing_schema_refuse_whole_plan() {
        let (store, cases) = fixture();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let foreign = AdmittedOwner::from_admission("foreign-owner").unwrap();
        let first = cases[0]["message"].clone();
        assert!(store
            .phone_audio_candidates(&foreign, "alias", &identity(), &[first.clone()])
            .is_err());
        let mut wrong = identity();
        wrong.peer_id = "other".into();
        assert!(store
            .phone_audio_candidates(&owner, "alias", &wrong, &[first.clone()])
            .is_err());
        for (field, value) in [
            ("source", json!("sms")),
            ("body", json!("stale")),
            ("sender", json!("foreign")),
            ("direction", json!("incoming")),
            ("received_at", json!(99)),
            ("message_id", json!("deleted")),
        ] {
            let mut stale = first.clone();
            stale[field] = value;
            assert!(store
                .phone_audio_candidates(&owner, "alias", &identity(), &[stale])
                .is_err());
        }
        let mut stale_second = cases[1]["message"].clone();
        stale_second["body"] = json!("changed second");
        assert!(store
            .phone_audio_candidates(&owner, "alias", &identity(), &[first.clone(), stale_second])
            .is_err());
        assert!(store
            .phone_audio_candidates(&owner, "alias", &identity(), &[first.clone(), first])
            .is_err());
        let blank = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        assert!(blank
            .phone_audio_candidates(&owner, "alias", &identity(), &[])
            .is_err());
    }
}
