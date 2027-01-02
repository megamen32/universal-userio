//! Strict decoding of already supplied v1 receipt bytes only. No path, DB,
//! network, recording availability or ownership proof. The independent durable
//! claim and original locked archive verification remain mandatory.
//! Top-level object keys must be unique; nested objects/arrays are not valid
//! fields in this exact scalar schema.

use crate::{
    phone_archive_manifest::canonical_call_id,
    phone_archive_receipt::{
        configured_host, fingerprint, ArchiveReceiptFacts, DurableArchiveClaimFacts,
    },
};
use serde::de::{Deserialize, Deserializer, Error, MapAccess, Visitor};
use serde_json::Value;
use std::{collections::BTreeMap, fmt};

const MAX_BYTES: usize = 8192;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ReceiptDecodeError;

struct UniqueObject(BTreeMap<String, Value>);

impl<'de> Deserialize<'de> for UniqueObject {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct ObjectVisitor;
        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = UniqueObject;
            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("exact receipt object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<UniqueObject, M::Error> {
                let mut unique = BTreeMap::new();
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    if unique.insert(key, value).is_some() {
                        return Err(M::Error::custom("duplicate receipt key"));
                    }
                }
                Ok(UniqueObject(unique))
            }
        }
        decoder.deserialize_map(ObjectVisitor)
    }
}

/// Decoded fields, not verified archive ownership. No Debug output of values.
pub(crate) struct DecodedArchiveReceipt {
    owner: String,
    account_ref: String,
    peer_ref: String,
    call_id: String,
    fingerprint: String,
    host: String,
    bytes: u64,
}

impl DecodedArchiveReceipt {
    /// Supply only decoded receipt facts to the existing correlation gate.
    /// The durable claim argument must come independently from its trusted
    /// source; this object cannot provide that claim.
    pub(crate) fn facts(&self) -> ArchiveReceiptFacts<'_> {
        ArchiveReceiptFacts {
            identity: DurableArchiveClaimFacts {
                schema: "phone-archive-v1",
                owner: &self.owner,
                account_ref: &self.account_ref,
                peer_ref: &self.peer_ref,
                call_id: &self.call_id,
                fingerprint: &self.fingerprint,
            },
            host: &self.host,
            bytes: self.bytes,
            published: true,
        }
    }
}

pub(crate) fn decode_phone_archive_receipt(
    raw: &[u8],
) -> Result<DecodedArchiveReceipt, ReceiptDecodeError> {
    if raw.is_empty() || raw.len() > MAX_BYTES {
        return Err(ReceiptDecodeError);
    }
    let UniqueObject(fields) = serde_json::from_slice(raw).map_err(|_| ReceiptDecodeError)?;
    // Exactly nine expected members, all scalars; no omitted, foreign or extra
    // fields. Legacy two-field descriptions cannot be upgraded by parsing.
    if fields.len() != 9 {
        return Err(ReceiptDecodeError);
    }
    let text = |key: &str| {
        fields
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or(ReceiptDecodeError)
    };
    let owner = text("user_id")?;
    let account_ref = text("account_ref")?;
    let peer_ref = text("peer_ref")?;
    let call_id = text("call_id")?;
    let fp = text("fingerprint")?;
    let host = text("host")?;
    let bytes = fields
        .get("bytes")
        .and_then(Value::as_u64)
        .ok_or(ReceiptDecodeError)?;
    if text("schema")? != "phone-archive-v1"
        || !canonical_call_id(call_id)
        || !fingerprint(fp)
        || !configured_host(host)
        || bytes > 512 * 1024 * 1024
        || fields.get("published").and_then(Value::as_bool) != Some(true)
    {
        return Err(ReceiptDecodeError);
    }
    Ok(DecodedArchiveReceipt {
        owner: owner.into(),
        account_ref: account_ref.into(),
        peer_ref: peer_ref.into(),
        call_id: call_id.into(),
        fingerprint: fp.into(),
        host: host.into(),
        bytes,
    })
}

/// Exact historical SSH importer description, never an owner claim or v1
/// receipt. Only the claim-fenced same-owner history observer may consume it.
#[cfg(feature = "audited-writer-sqlite")]
pub(super) fn validate_legacy_archive_receipt(
    raw: &[u8],
    configured_recording_host: &str,
) -> Result<(), ReceiptDecodeError> {
    if raw.is_empty() || raw.len() > MAX_BYTES || !configured_host(configured_recording_host) {
        return Err(ReceiptDecodeError);
    }
    let UniqueObject(fields) = serde_json::from_slice(raw).map_err(|_| ReceiptDecodeError)?;
    if fields.len() != 2 {
        return Err(ReceiptDecodeError);
    }
    let host = fields
        .get("host")
        .and_then(Value::as_str)
        .ok_or(ReceiptDecodeError)?;
    let fp = fields
        .get("fingerprint")
        .and_then(Value::as_str)
        .ok_or(ReceiptDecodeError)?;
    if (host != configured_recording_host && host != "server-44") || !fingerprint(fp) {
        return Err(ReceiptDecodeError);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        call_audio_projection::OwnedAudioScope,
        phone_archive_receipt::{correlate_phone_archive_receipt, ArchiveCorrelationError},
        AdmittedOwner,
    };

    #[test]
    fn exact_unique_scalar_receipt_cases() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/phone_archive_receipt_decode.json"
        ))
        .unwrap();
        for case in cases.as_array().unwrap() {
            let raw = case["raw"].as_str().unwrap();
            let got = decode_phone_archive_receipt(raw.as_bytes());
            assert_eq!(
                got.is_ok(),
                case["expected"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn bounded_parse_does_not_supply_independent_claim() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/phone_archive_receipt_decode.json"
        ))
        .unwrap();
        let raw = cases[0]["raw"].as_str().unwrap();
        let mut bytes = raw.as_bytes().to_vec();
        bytes.resize(MAX_BYTES, b' ');
        let decoded = decode_phone_archive_receipt(&bytes).unwrap();
        bytes.push(b' ');
        assert!(decode_phone_archive_receipt(&bytes).is_err());
        let facts = decoded.facts();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let scope = OwnedAudioScope {
            owner: "fixture-owner",
            conversation_id: "fixture-conv",
            source: "phone",
            account_ref: "fixture-account",
            peer_ref: "fixture-peer",
        };
        let call = "01234567-89ab-cdef-0123-456789abcdef";
        let message = serde_json::json!({"source":"phone","sender":call,
            "message_id":format!("agentcall-archive-{call}"),"direction":"system","body":"Звонок завершён"});
        assert_eq!(
            correlate_phone_archive_receipt(
                &owner,
                scope,
                call,
                &message,
                "fixture-host",
                None,
                Some(&facts)
            ),
            Err(ArchiveCorrelationError::MissingVerifiedFacts)
        );
    }
}
