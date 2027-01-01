//! Pure bounded decode of supplied canonical archive claim data. The old
//! settings key is global, not owner-scoped; no settings/DB lookup is added.
//! The existing authorized locked independent claim source remains mandatory.
//! These fields are parsed data, not a durable ownership proof or grant.

use crate::{
    call_audio_projection::OwnedAudioScope, phone_archive_manifest::canonical_call_id,
    phone_archive_receipt::fingerprint, AdmittedOwner,
};
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write};

const MAX_CLAIM_BYTES: usize = 8192; // Conservative bound; legacy decode has no cap.

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ClaimDecodeError;

/// Deliberately separate from DurableArchiveClaimFacts: only the future
/// trusted locked source may attest that a decoded claim is actually durable.
pub(crate) struct DecodedClaimData {
    pub(crate) schema: String,
    pub(crate) owner: String,
    pub(crate) account_ref: String,
    pub(crate) peer_ref: String,
    pub(crate) call_id: String,
    pub(crate) fingerprint: String,
}

fn canonical_ascii(fields: &BTreeMap<&str, &str>) -> Result<String, ClaimDecodeError> {
    let utf8 = serde_json::to_string(fields).map_err(|_| ClaimDecodeError)?;
    // Existing Python json.dumps(sort_keys=True,separators=(',',':')):
    // ensure_ascii=True includes DEL and supplementary surrogate pairs.
    let mut ascii = String::new();
    for c in utf8.chars() {
        if (c as u32) < 0x7f {
            ascii.push(c);
        } else {
            let mut buffer = [0u16; 2];
            for unit in c.encode_utf16(&mut buffer).iter() {
                write!(ascii, "\\u{unit:04x}").map_err(|_| ClaimDecodeError)?;
            }
        }
    }
    Ok(ascii)
}

pub(crate) fn decode_phone_archive_claim(
    owner: &AdmittedOwner<'_>,
    scope: OwnedAudioScope<'_>,
    canonical_call: &str,
    raw: &[u8],
) -> Result<DecodedClaimData, ClaimDecodeError> {
    if raw.is_empty()
        || raw.len() > MAX_CLAIM_BYTES
        || scope.owner != owner.user_id()
        || scope.source != "phone"
        || scope.conversation_id.is_empty()
        || scope.account_ref.is_empty()
        || scope.peer_ref.is_empty()
        || !canonical_call_id(canonical_call)
    {
        return Err(ClaimDecodeError);
    }
    let value: Value = serde_json::from_slice(raw).map_err(|_| ClaimDecodeError)?;
    let fields = value.as_object().ok_or(ClaimDecodeError)?;
    if fields.len() != 6 {
        return Err(ClaimDecodeError);
    }
    let text = |key: &str| {
        fields
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or(ClaimDecodeError)
    };
    let schema = text("schema")?;
    let user = text("user_id")?;
    let account = text("account_ref")?;
    let peer = text("peer_ref")?;
    let call = text("call_id")?;
    let fp = text("fingerprint")?;
    if schema != "phone-archive-v1"
        || user != scope.owner
        || account != scope.account_ref
        || peer != scope.peer_ref
        || call != canonical_call
        || !fingerprint(fp)
    {
        return Err(ClaimDecodeError);
    }
    let canonical = BTreeMap::from([
        ("schema", schema),
        ("user_id", user),
        ("account_ref", account),
        ("peer_ref", peer),
        ("call_id", call),
        ("fingerprint", fp),
    ]);
    // Exact equality also rejects duplicates (even if a JSON map collapsed
    // them), escaped aliases, alternate ordering, whitespace and noncanonical
    // Unicode encodings. Unrepresentable malformed Unicode refuses.
    if canonical_ascii(&canonical)?.as_bytes() != raw {
        return Err(ClaimDecodeError);
    }
    Ok(DecodedClaimData {
        schema: schema.into(),
        owner: user.into(),
        account_ref: account.into(),
        peer_ref: peer.into(),
        call_id: call.into(),
        fingerprint: fp.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const CALL: &str = "01234567-89ab-cdef-0123-456789abcdef";
    fn scope<'a>(owner: &'a str, account: &'a str, peer: &'a str) -> OwnedAudioScope<'a> {
        OwnedAudioScope {
            owner,
            conversation_id: "fixture-conv",
            source: "phone",
            account_ref: account,
            peer_ref: peer,
        }
    }
    #[test]
    fn exact_old_canonical_claim_decoder_and_scope_cases() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/phone_archive_claim.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
            let scope = scope(
                owner.user_id(),
                case["account"].as_str().unwrap(),
                case["peer"].as_str().unwrap(),
            );
            let got = decode_phone_archive_claim(
                &owner,
                scope,
                CALL,
                case["raw"].as_str().unwrap().as_bytes(),
            );
            assert_eq!(
                got.is_ok(),
                case["expected"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
            if let Ok(data) = got {
                assert_eq!(data.schema, "phone-archive-v1");
                assert_eq!(data.owner, scope.owner);
                assert_eq!(data.account_ref, scope.account_ref);
                assert_eq!(data.peer_ref, scope.peer_ref);
                assert_eq!(data.call_id, CALL);
                assert_eq!(data.fingerprint, "a".repeat(64));
            }
        }
    }
    #[test]
    fn bounds_and_foreign_owner_refuse() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/phone_archive_claim.json"))
                .unwrap();
        let raw = cases[0]["raw"].as_str().unwrap().as_bytes();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let foreign = AdmittedOwner::from_admission("foreign-owner").unwrap();
        let scope = scope("fixture-owner", "fixture-account", "fixture-peer");
        assert!(decode_phone_archive_claim(&foreign, scope, CALL, raw).is_err());
        assert!(decode_phone_archive_claim(&owner, scope, CALL, &[]).is_err());
        let mut oversized = raw.to_vec();
        oversized.resize(MAX_CLAIM_BYTES + 1, b' ');
        assert!(decode_phone_archive_claim(&owner, scope, CALL, &oversized).is_err());
    }
}
