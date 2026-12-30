//! Pure manifest metadata validation for an already admitted owned phone call.
//! The caller supplies canonical call identity and bounded manifest bytes from
//! a future trusted archive adapter. This does not open files, verify archive
//! ownership/receipt, read transcripts or WAV, or prove recording availability.

use crate::{call_audio_projection::OwnedAudioScope, AdmittedOwner};
use serde_json::Value;

const MAX_MANIFEST_BYTES: usize = 65_536;
const RATES: &[u64] = &[8000, 12000, 16000, 24000, 32000, 44100, 48000];

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PhoneManifestFacts {
    pub(crate) sample_rate: u32,
    pub(crate) manifest_complete: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PhoneManifestError;

pub(crate) fn canonical_call_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}

/// Mirrors _recording's manifest correlation and numeric fields only.
/// A noncanonical ID, blank scope or invalid/unavailable manifest refuses.
/// Canonical UUID conversion and authoritative identity are upstream; no
/// inference from request strings or manifest fields establishes ownership.
pub(crate) fn phone_manifest_facts(
    owner: &AdmittedOwner<'_>,
    scope: OwnedAudioScope<'_>,
    canonical_call: &str,
    manifest_bytes: &[u8],
) -> Result<PhoneManifestFacts, PhoneManifestError> {
    if scope.owner != owner.user_id()
        || scope.source != "phone"
        || scope.conversation_id.is_empty()
        || scope.account_ref.is_empty()
        || scope.peer_ref.is_empty()
        || !canonical_call_id(canonical_call)
        || manifest_bytes.is_empty()
        || manifest_bytes.len() > MAX_MANIFEST_BYTES
    {
        return Err(PhoneManifestError);
    }
    let value: Value = serde_json::from_slice(manifest_bytes).map_err(|_| PhoneManifestError)?;
    let fields = value.as_object().ok_or(PhoneManifestError)?;
    let peer = fields
        .get("peerFields")
        .and_then(Value::as_object)
        .ok_or(PhoneManifestError)?;
    if fields.get("callId").and_then(Value::as_str) != Some(canonical_call)
        || peer.get("accountRef").and_then(Value::as_str) != Some(scope.account_ref)
        || peer.get("peerRef").map_or(Some(""), Value::as_str) != Some(scope.peer_ref)
    {
        return Err(PhoneManifestError);
    }
    let rate = match fields.get("sampleRate") {
        None => 8000,
        Some(value) => value.as_u64().ok_or(PhoneManifestError)?,
    };
    if !RATES.contains(&rate) {
        return Err(PhoneManifestError);
    }
    Ok(PhoneManifestFacts {
        sample_rate: rate as u32,
        manifest_complete: fields.get("complete").and_then(Value::as_bool) == Some(true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const CALL: &str = "01234567-89ab-cdef-0123-456789abcdef";
    fn scope() -> OwnedAudioScope<'static> {
        OwnedAudioScope {
            owner: "fixture-owner",
            conversation_id: "fixture-conversation",
            source: "phone",
            account_ref: "fixture-account",
            peer_ref: "fixture-peer",
        }
    }

    #[test]
    fn exact_old_python_manifest_field_cases() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/phone_archive_manifest.json"
        ))
        .unwrap();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        for case in cases.as_array().unwrap() {
            let bytes = serde_json::to_vec(&case["manifest"]).unwrap();
            let result = phone_manifest_facts(&owner, scope(), CALL, &bytes);
            if case["expected"].is_null() {
                assert!(result.is_err(), "{}", case["name"]);
            } else {
                assert_eq!(
                    result,
                    Ok(PhoneManifestFacts {
                        sample_rate: case["expected"]["sample_rate"].as_u64().unwrap() as u32,
                        manifest_complete: case["expected"]["manifest_complete"].as_bool().unwrap(),
                    }),
                    "{}",
                    case["name"]
                );
            }
        }
    }

    #[test]
    fn invalid_scope_canonical_id_and_bounded_bytes_refuse() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let foreign = AdmittedOwner::from_admission("foreign-owner").unwrap();
        let valid=br#"{"callId":"01234567-89ab-cdef-0123-456789abcdef","peerFields":{"accountRef":"fixture-account","peerRef":"fixture-peer"}}"#;
        assert!(phone_manifest_facts(&foreign, scope(), CALL, valid).is_err());
        let mut wrong = scope();
        wrong.account_ref = "wrong";
        assert!(phone_manifest_facts(&owner, wrong, CALL, valid).is_err());
        let mut wrong = scope();
        wrong.peer_ref = "";
        assert!(phone_manifest_facts(&owner, wrong, CALL, valid).is_err());
        assert!(phone_manifest_facts(&owner, scope(), "not-canonical", valid).is_err());
        assert!(phone_manifest_facts(&owner, scope(), CALL, b"{invalid").is_err());
        let mut oversized = valid.to_vec();
        oversized.resize(MAX_MANIFEST_BYTES + 1, b' ');
        assert!(phone_manifest_facts(&owner, scope(), CALL, &oversized).is_err());
        oversized.truncate(MAX_MANIFEST_BYTES);
        assert!(phone_manifest_facts(&owner, scope(), CALL, &oversized).is_ok());
    }
}
