//! Pure correlation of an independently verified v1 durable archive claim
//! and already decoded unique receipt fields. Not an ownership lookup,
//! receipt parser, filesystem proof, credential, grant or availability result.
//! Legacy no-claim/no-receipt/old importer branches remain unsupported here.
//! The existing trusted adapter must provide exact field-set/unique-key and
//! bounded-file validation before constructing these typed facts, with the
//! original lock/commit and canonical UUID-from-current-message guarantees.

use crate::{
    call_audio_projection::OwnedAudioScope, phone_archive_manifest::canonical_call_id,
    AdmittedOwner,
};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct DurableArchiveClaimFacts<'a> {
    pub(crate) schema: &'a str,
    pub(crate) owner: &'a str,
    pub(crate) account_ref: &'a str,
    pub(crate) peer_ref: &'a str,
    pub(crate) call_id: &'a str,
    pub(crate) fingerprint: &'a str,
}

/// All nine exact v1 fields already decoded by the trusted unique-key parser.
/// The embedded values are not an independent DB claim.
pub(crate) struct ArchiveReceiptFacts<'a> {
    pub(crate) identity: DurableArchiveClaimFacts<'a>,
    pub(crate) host: &'a str,
    pub(crate) bytes: u64,
    pub(crate) published: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ArchiveCorrelationError {
    MissingVerifiedFacts,
    InvalidCorrelation,
}

pub(crate) fn fingerprint(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn configured_host(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
}

/// Validate correlation only. Success has no recording metadata, path, access
/// decision or media output. The canonical call argument must be the actual
/// existing UUID normalization of this previously verified live message.
pub(crate) fn correlate_phone_archive_receipt(
    owner: &AdmittedOwner<'_>,
    scope: OwnedAudioScope<'_>,
    canonical_call: &str,
    message: &Value,
    configured_recording_host: &str,
    durable_claim: Option<&DurableArchiveClaimFacts<'_>>,
    receipt: Option<&ArchiveReceiptFacts<'_>>,
) -> Result<(), ArchiveCorrelationError> {
    let claim = durable_claim.ok_or(ArchiveCorrelationError::MissingVerifiedFacts)?;
    let receipt = receipt.ok_or(ArchiveCorrelationError::MissingVerifiedFacts)?;
    if scope.owner != owner.user_id()
        || scope.source != "phone"
        || scope.conversation_id.is_empty()
        || scope.account_ref.is_empty()
        || scope.peer_ref.is_empty()
        || !canonical_call_id(canonical_call)
        || claim.schema != "phone-archive-v1"
        || claim.owner != scope.owner
        || claim.account_ref != scope.account_ref
        || claim.peer_ref != scope.peer_ref
        || claim.call_id != canonical_call
        || !fingerprint(claim.fingerprint)
        || receipt.identity != *claim
        || !configured_host(configured_recording_host)
        || (receipt.host != configured_recording_host && receipt.host != "server-44")
        || !receipt.published
        || receipt.bytes > 512 * 1024 * 1024
        || message["source"].as_str() != Some(scope.source)
        // The v1 producer stores the canonical UUID in sender. Never accept
        // a different nonempty sender based on a separately supplied ID.
        || message["sender"].as_str() != Some(canonical_call)
        || message["message_id"].as_str()
            != Some(format!("agentcall-archive-{canonical_call}").as_str())
        || message["direction"].as_str() != Some("system")
        || message["body"].as_str() != Some("Звонок завершён")
    {
        return Err(ArchiveCorrelationError::InvalidCorrelation);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const CALL: &str = "01234567-89ab-cdef-0123-456789abcdef";
    fn scope() -> OwnedAudioScope<'static> {
        OwnedAudioScope {
            owner: "fixture-owner",
            conversation_id: "fixture-conv",
            source: "phone",
            account_ref: "fixture-account",
            peer_ref: "fixture-peer",
        }
    }
    fn claim(value: &Value) -> DurableArchiveClaimFacts<'_> {
        DurableArchiveClaimFacts {
            schema: value["schema"].as_str().unwrap(),
            owner: value["user_id"].as_str().unwrap(),
            account_ref: value["account_ref"].as_str().unwrap(),
            peer_ref: value["peer_ref"].as_str().unwrap(),
            call_id: value["call_id"].as_str().unwrap(),
            fingerprint: value["fingerprint"].as_str().unwrap(),
        }
    }
    fn receipt(value: &Value) -> ArchiveReceiptFacts<'_> {
        ArchiveReceiptFacts {
            identity: claim(value),
            host: value["host"].as_str().unwrap(),
            bytes: value["bytes"].as_u64().unwrap(),
            published: value["published"].as_bool().unwrap(),
        }
    }

    #[test]
    fn exact_old_v1_receipt_correlation_on_synthetic_facts() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/phone_archive_receipt.json"))
                .unwrap();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        for case in cases.as_array().unwrap() {
            let claim = claim(&case["claim"]);
            let receipt = receipt(&case["receipt"]);
            let got = correlate_phone_archive_receipt(
                &owner,
                scope(),
                CALL,
                &case["message"],
                "fixture-host",
                Some(&claim),
                Some(&receipt),
            );
            assert_eq!(
                got.is_ok(),
                case["expected"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn missing_legacy_and_foreign_facts_never_correlate() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/phone_archive_receipt.json"))
                .unwrap();
        let valid = &cases[0];
        let claim = claim(&valid["claim"]);
        let receipt = receipt(&valid["receipt"]);
        let message = &valid["message"];
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let foreign = AdmittedOwner::from_admission("foreign-owner").unwrap();
        for (binding, receipt) in [(None, None), (None, Some(&receipt)), (Some(&claim), None)] {
            assert_eq!(
                correlate_phone_archive_receipt(
                    &owner,
                    scope(),
                    CALL,
                    message,
                    "fixture-host",
                    binding,
                    receipt
                ),
                Err(ArchiveCorrelationError::MissingVerifiedFacts)
            );
        }
        assert!(correlate_phone_archive_receipt(
            &foreign,
            scope(),
            CALL,
            message,
            "fixture-host",
            Some(&claim),
            Some(&receipt)
        )
        .is_err());
        assert!(correlate_phone_archive_receipt(
            &owner,
            scope(),
            "not-canonical",
            message,
            "fixture-host",
            Some(&claim),
            Some(&receipt)
        )
        .is_err());
        let mut mismatch = message.clone();
        mismatch["sender"] = serde_json::json!("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");
        assert!(correlate_phone_archive_receipt(
            &owner,
            scope(),
            CALL,
            &mismatch,
            "fixture-host",
            Some(&claim),
            Some(&receipt)
        )
        .is_err());
        let mut wrong = scope();
        wrong.account_ref = "wrong";
        assert!(correlate_phone_archive_receipt(
            &owner,
            wrong,
            CALL,
            message,
            "fixture-host",
            Some(&claim),
            Some(&receipt)
        )
        .is_err());
    }
}
