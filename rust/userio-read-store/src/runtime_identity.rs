//! Private GET /v1/runtime release identity projection, not health/readiness.
//! Existing general-principal authentication and restricted-scope checks must
//! have happened via the mandatory adapter; no new authority or public route.
//! Release file access and validated startup facts belong to the actual boot
//! adapter, not this pure projection. Never consult Git or infer verification.
use crate::owner_read_router::OwnerGetReply;
use serde_json::{json, Value};

const PATH: &str = "/v1/runtime";
const MAX_RELEASE_BYTES: usize = 4096;

pub(crate) struct ReleaseFileFacts<'a> {
    /// Result of the actual trusted adapter's lstat, not a request assertion.
    pub(crate) regular_file: bool,
    /// stat.S_IMODE equivalent, including any special permission bits.
    pub(crate) mode: u32,
    pub(crate) reported_size: u64,
    pub(crate) bytes: &'a [u8],
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RuntimeIdentity {
    verified: Option<(String, String)>,
}

fn schema_one(value: &Value) -> bool {
    // Python load_runtime_identity uses numeric equality to 1 but explicitly
    // excludes bool. JSON 1.0 therefore has the same normalized result as 1.
    value.as_f64() == Some(1.0)
}

fn lower_hex(value: &Value, length: usize) -> Option<&str> {
    let text = value.as_str()?;
    (text.len() == length
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then_some(text)
}

impl RuntimeIdentity {
    /// Existing strict release-file parser, with read effects supplied as
    /// validated facts. Size mismatch is additionally refused (never report
    /// verification from a changed/truncated file). No actual file read here.
    pub(crate) fn from_release_facts(facts: Option<ReleaseFileFacts<'_>>) -> Self {
        let Some(facts) = facts else {
            return Self::default();
        };
        if !facts.regular_file
            || facts.mode != 0o644
            || facts.reported_size > MAX_RELEASE_BYTES as u64
            || facts.bytes.len() as u64 != facts.reported_size
        {
            return Self::default();
        }
        let Ok(payload) = serde_json::from_slice::<Value>(facts.bytes) else {
            return Self::default();
        };
        let Some(object) = payload.as_object() else {
            return Self::default();
        };
        if object.len() != 3
            || !object.contains_key("schema_version")
            || !object.contains_key("commit")
            || !object.contains_key("manifest_sha256")
        {
            return Self::default();
        }
        Self::verified_fields(&payload)
    }

    fn verified_fields(payload: &Value) -> Self {
        if !schema_one(&payload["schema_version"]) {
            return Self::default();
        }
        match (
            lower_hex(&payload["commit"], 40),
            lower_hex(&payload["manifest_sha256"], 64),
        ) {
            (Some(commit), Some(hash)) => Self {
                verified: Some((commit.to_owned(), hash.to_owned())),
            },
            _ => Self::default(),
        }
    }

    /// The Python HTTP factory allowlists these four fields from the trusted
    /// loader result. The native typed identity holds no other runtime data;
    /// arbitrary request/startup maps can never set a verified flag here.
    pub(crate) fn public_fields(&self) -> Value {
        match &self.verified {
            Some((commit, hash)) => json!({"schema_version":1,"commit":commit,
                "manifest_sha256":hash,"verified":true}),
            None => {
                json!({"schema_version":1,"commit":null,"manifest_sha256":null,"verified":false})
            }
        }
    }
}

/// Outcomes of the existing general GET gate, not a new token or principal
/// mechanism. The real adapter must preserve the order of the Python outer
/// checks and supply its exact decision. Read-only and ordinary service/user
/// principals may pass when the old route permits; this is not owner-only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RuntimeMetadataDenied {
    InboundScope,
    MeetingRecorderScope,
    MessengerScope,
    Unauthorized,
    ReadOnlyToken,
    Unavailable,
}

pub(crate) trait RuntimeMetadataAdmission {
    fn admit_runtime_metadata_get(
        &self,
        method: &str,
        path: &str,
    ) -> Result<(), RuntimeMetadataDenied>;
}

pub(crate) fn route_runtime_get(
    admission: &impl RuntimeMetadataAdmission,
    identity: &RuntimeIdentity,
    method: &str,
    path: &str,
) -> OwnerGetReply {
    if method != "GET" || path != PATH {
        return OwnerGetReply::Unhandled;
    }
    // Existing outer gate must run before any metadata response.
    if let Err(denial) = admission.admit_runtime_metadata_get(method, path) {
        let (status, error) = match denial {
            RuntimeMetadataDenied::InboundScope => (403, "inbound_scope_denied"),
            RuntimeMetadataDenied::MeetingRecorderScope => (403, "meeting_recording_scope_only"),
            RuntimeMetadataDenied::MessengerScope => (403, "messenger_scope_only"),
            RuntimeMetadataDenied::Unauthorized => (401, "unauthorized"),
            RuntimeMetadataDenied::ReadOnlyToken => (403, "read_only_token"),
            // Missing runtime integration is not a successful release or readiness.
            RuntimeMetadataDenied::Unavailable => (503, "runtime metadata unavailable"),
        };
        return OwnerGetReply::Handled {
            status,
            body: json!({"error":error}),
        };
    }
    OwnerGetReply::Handled {
        status: 200,
        body: identity.public_fields(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn payload() -> Value {
        json!({"schema_version":1,"commit":"a".repeat(40),"manifest_sha256":"b".repeat(64)})
    }
    fn facts(bytes: &[u8]) -> ReleaseFileFacts<'_> {
        ReleaseFileFacts {
            regular_file: true,
            mode: 0o644,
            reported_size: bytes.len() as u64,
            bytes,
        }
    }
    fn verified() -> Value {
        let mut value = payload();
        value["verified"] = json!(true);
        value
    }
    fn unverified() -> Value {
        json!({"schema_version":1,"commit":null,"manifest_sha256":null,"verified":false})
    }

    #[test]
    fn exact_release_facts_and_unverified_missing_or_malformed() {
        let bytes = serde_json::to_vec(&payload()).unwrap();
        assert_eq!(
            RuntimeIdentity::from_release_facts(Some(facts(&bytes))).public_fields(),
            verified()
        );
        let mut float = payload();
        float["schema_version"] = json!(1.0);
        let float = serde_json::to_vec(&float).unwrap();
        assert_eq!(
            RuntimeIdentity::from_release_facts(Some(facts(&float))).public_fields(),
            verified()
        );
        for malformed in [
            ReleaseFileFacts {
                regular_file: false,
                ..facts(&bytes)
            },
            ReleaseFileFacts {
                mode: 0o666,
                ..facts(&bytes)
            },
            ReleaseFileFacts {
                mode: 0o4644,
                ..facts(&bytes)
            },
            ReleaseFileFacts {
                reported_size: 4097,
                ..facts(&bytes)
            },
            ReleaseFileFacts {
                reported_size: 1,
                ..facts(&bytes)
            },
            facts(b"not-json"),
            facts(b"\xff"),
        ] {
            assert_eq!(
                RuntimeIdentity::from_release_facts(Some(malformed)).public_fields(),
                unverified()
            );
        }
        let mut cases = Vec::new();
        for field in [
            ("schema_version", json!(true)),
            ("schema_version", json!("1")),
            ("commit", json!("A".repeat(40))),
            ("manifest_sha256", json!("short")),
            ("extra", json!("synthetic hidden metadata")),
        ] {
            let mut case = payload();
            case[field.0] = field.1;
            cases.push(case);
        }
        for case in cases {
            let bytes = serde_json::to_vec(&case).unwrap();
            assert_eq!(
                RuntimeIdentity::from_release_facts(Some(facts(&bytes))).public_fields(),
                unverified()
            );
        }
        assert_eq!(
            RuntimeIdentity::from_release_facts(None).public_fields(),
            unverified()
        );
    }

    struct Gate {
        result: Result<(), RuntimeMetadataDenied>,
        calls: Cell<usize>,
    }
    impl RuntimeMetadataAdmission for Gate {
        fn admit_runtime_metadata_get(
            &self,
            method: &str,
            path: &str,
        ) -> Result<(), RuntimeMetadataDenied> {
            assert_eq!((method, path), ("GET", PATH));
            self.calls.set(self.calls.get() + 1);
            self.result
        }
    }

    #[test]
    fn existing_private_gate_and_exact_four_field_allowlist() {
        let bytes = serde_json::to_vec(&payload()).unwrap();
        let identity = RuntimeIdentity::from_release_facts(Some(facts(&bytes)));
        assert_eq!(identity.public_fields().as_object().unwrap().len(), 4);
        let gate = Gate {
            result: Ok(()),
            calls: Cell::new(0),
        };
        assert_eq!(
            route_runtime_get(&gate, &identity, "POST", PATH),
            OwnerGetReply::Unhandled
        );
        assert_eq!(
            route_runtime_get(&gate, &identity, "GET", "/v1/runtime/"),
            OwnerGetReply::Unhandled
        );
        assert_eq!(gate.calls.get(), 0);
        assert_eq!(
            route_runtime_get(&gate, &identity, "GET", PATH),
            OwnerGetReply::Handled {
                status: 200,
                body: verified()
            }
        );
        assert_eq!(gate.calls.get(), 1);

        for (deny, status, message) in [
            (
                RuntimeMetadataDenied::InboundScope,
                403,
                "inbound_scope_denied",
            ),
            (
                RuntimeMetadataDenied::MeetingRecorderScope,
                403,
                "meeting_recording_scope_only",
            ),
            (
                RuntimeMetadataDenied::MessengerScope,
                403,
                "messenger_scope_only",
            ),
            (RuntimeMetadataDenied::Unauthorized, 401, "unauthorized"),
            (RuntimeMetadataDenied::ReadOnlyToken, 403, "read_only_token"),
            (
                RuntimeMetadataDenied::Unavailable,
                503,
                "runtime metadata unavailable",
            ),
        ] {
            let gate = Gate {
                result: Err(deny),
                calls: Cell::new(0),
            };
            assert_eq!(
                route_runtime_get(&gate, &identity, "GET", PATH),
                OwnerGetReply::Handled {
                    status,
                    body: json!({"error":message})
                }
            );
            assert_eq!(gate.calls.get(), 1);
        }
        let missing = RuntimeIdentity::from_release_facts(None);
        assert_eq!(
            route_runtime_get(
                &Gate {
                    result: Ok(()),
                    calls: Cell::new(0)
                },
                &missing,
                "GET",
                PATH
            ),
            OwnerGetReply::Handled {
                status: 200,
                body: unverified()
            }
        );
    }
}
