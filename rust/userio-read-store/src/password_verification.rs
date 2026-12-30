//! Private password comparison only, not account lookup, admission, or login
//! effects. The caller must supply the actual row for the requested username.
//! No token/session/owner construction or credential loading occurs here.

use ring::pbkdf2;
use std::num::NonZeroU32;

const LEGACY_ITERATIONS: u32 = 310_000;
const DUMMY_SALT: [u8; 16] = [0; 16];
const DUMMY_EXPECTED: [u8; 32] = [0; 32];

/// Already-selected password metadata from the existing trusted store.
/// This is intentionally not a principal. Do not construct from request data.
pub(crate) struct PasswordRecord<'a> {
    pub(crate) salt: &'a [u8],
    pub(crate) expected: &'a [u8],
    pub(crate) iterations: i64,
    pub(crate) auth_kind: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PasswordVerificationError {
    InvalidIterations,
}

/// Private successful comparison marker, never a principal or permission.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct PasswordMatch(());

fn valid_iterations(value: i64) -> Result<NonZeroU32, PasswordVerificationError> {
    // Python/OpenSSL PBKDF2 accepts positive signed-int iteration counts.
    let count = u32::try_from(value)
        .ok()
        .filter(|value| *value <= i32::MAX as u32)
        .and_then(NonZeroU32::new);
    count.ok_or(PasswordVerificationError::InvalidIterations)
}

/// Existing authenticate_credentials digest semantics only. An absent row
/// still incurs the legacy dummy derivation and can never return a match.
/// Wrong stored hash length also incurs fixed-output derivation, then refuses.
/// Auth kind is checked only after comparison, preserving passwordless refusal.
pub(crate) fn verify_password(
    password: &str,
    row: Option<PasswordRecord<'_>>,
) -> Result<Option<PasswordMatch>, PasswordVerificationError> {
    let (salt, expected, iterations) = match &row {
        Some(record) => (
            record.salt,
            <&[u8; 32]>::try_from(record.expected).ok(),
            valid_iterations(record.iterations)?,
        ),
        None => (
            DUMMY_SALT.as_slice(),
            None,
            NonZeroU32::new(LEGACY_ITERATIONS).expect("positive constant"),
        ),
    };
    // ring performs PBKDF2-HMAC-SHA256 and its maintained constant-time
    // comparison on a full 32-byte value, including absent/malformed rows.
    let equal = pbkdf2::verify(
        pbkdf2::PBKDF2_HMAC_SHA256,
        iterations,
        salt,
        password.as_bytes(),
        expected.unwrap_or(&DUMMY_EXPECTED),
    )
    .is_ok();
    let Some(record) = row else {
        return Ok(None);
    };
    if !equal || expected.is_none() {
        return Ok(None);
    }
    if !matches!(record.auth_kind, None | Some("") | Some("password")) {
        return Ok(None);
    }
    Ok(Some(PasswordMatch(())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn bytes(value: &Value) -> Vec<u8> {
        value.as_array().unwrap().iter().map(|n| n.as_u64().unwrap() as u8).collect()
    }

    #[test]
    fn exact_fictional_legacy_password_witnesses() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/password_verification.json"
        )).unwrap();
        for case in cases.as_array().unwrap() {
            let salt = bytes(&case["salt"]);
            let expected = bytes(&case["expected"]);
            let record = if case["absent"].as_bool().unwrap() {
                None
            } else {
                Some(PasswordRecord {
                    salt: &salt,
                    expected: &expected,
                    iterations: case["iterations"].as_i64().unwrap(),
                    auth_kind: case["auth_kind"].as_str(),
                })
            };
            let result = verify_password(case["attempt"].as_str().unwrap(), record);
            let observed = match result {
                Ok(Some(_)) => "match",
                Ok(None) => "none",
                Err(PasswordVerificationError::InvalidIterations) => "error",
            };
            assert_eq!(observed, case["outcome"].as_str().unwrap(), "{}", case["name"]);
        }
    }
}
