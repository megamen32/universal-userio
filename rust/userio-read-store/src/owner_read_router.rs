//! Internal composition of actual Python owner-read GET routes only. The caller
//! still owns raw request-target/query decoding, authenticates the principal,
//! and supplies the existing verified owner-session and capability adapter.
//! No public listener, fallback routing, or new principal/credential exists.
//! Unhandled means not migrated, not permission to dispatch elsewhere.

use crate::{
    conversations::ConversationListRow,
    owner_read_service::{OwnerReadAdmission, OwnerReadError, OwnerReadRequest},
    phone_history_handler::{handle_owner_phone_history, PhoneHistoryEffects},
    AdmittedOwner, ReadStore,
};
use serde_json::{json, Value};

#[path = "owner_accounts_projection.rs"]
pub(crate) mod owner_accounts_projection;
#[path = "owner_ai_preference.rs"]
mod owner_ai_preference;
#[path = "owner_reading_preference.rs"]
mod owner_reading_preference;
use owner_accounts_projection::{
    AccountProjectionError, AccountRouteAdmission, PublicAccountMetadata, PublicAccountRow,
};

#[derive(Debug, PartialEq)]
pub(crate) enum OwnerGetReply {
    Handled { status: u16, body: Value },
    Unhandled,
}

/// The exact raw decoded list query must be admitted before it is parsed.
/// Same owner-only adapter as phone, not a second authority; delegated grants
/// may not use this route since list output includes source-wide freshness.
pub(crate) trait OwnerGetAdmission<'a>: OwnerReadAdmission<'a> {
    /// Existing verified owner session and account visibility mask. The
    /// legacy read-disabled owner can still see the list; this is not a read
    /// capability grant. Unimplemented adapters deny by default.
    fn admit_accounts_route(
        &self,
        _decoded_query: &[(&str, &str)],
    ) -> Result<AccountRouteAdmission<'a>, OwnerReadError> {
        Err(OwnerReadError::Denied)
    }

    /// Existing GET reading preference is owner metadata, independent of the
    /// read-content capability. Only the exact verified direct-owner target
    /// may use it; unimplemented adapters deny rather than infer an owner.
    fn admit_reading_preference(
        &self,
        _decoded_query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        Err(OwnerReadError::Denied)
    }

    /// Existing GET AI pause preference is owner metadata, independent of
    /// read-content capability. The exact AI preference target is required;
    /// neither this lookup nor its response can invoke a model.
    fn admit_ai_preference(
        &self,
        _decoded_query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        Err(OwnerReadError::Denied)
    }

    fn admit_conversation_list(
        &self,
        decoded_query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError>;

    /// Same existing owner/session/read-capability gate for the recognized raw
    /// phone path, before percent decoding or parsing any query. The exact
    /// decoded request is checked again by the existing phone handler, bound
    /// to this same pre-admitted owner; neither supplies a new authority.
    fn admit_phone_route(
        &self,
        raw_path: &str,
        decoded_query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError>;
}

struct PhoneBoundAdmission<'a, 'b, A> {
    admission: &'b A,
    owner: &'a AdmittedOwner<'a>,
}
impl<'a, A: OwnerGetAdmission<'a>> OwnerReadAdmission<'a> for PhoneBoundAdmission<'a, '_, A> {
    fn admit_owner_read(
        &self,
        request: &OwnerReadRequest<'_>,
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        if !matches!(request, OwnerReadRequest::PhoneHistory { .. }) {
            return Err(OwnerReadError::Denied);
        }
        let owner = self.admission.admit_owner_read(request)?;
        if owner.user_id() != self.owner.user_id() {
            return Err(OwnerReadError::Denied);
        }
        Ok(owner)
    }
}

/// Actual legacy list handler performs scoped latest-text placeholder lookup
/// and per-conversation workspace policy evaluation before returning 200.
/// Required future runtime adapter performs these effects, for this same owner
/// and exact immutable rows only. A no-op/unavailable effect is not parity.
pub(crate) trait ConversationListEffects {
    /// The actual public-only metadata classifier must preserve the existing
    /// account-source/disconnect/transport policy and never return credentials.
    /// No default success when it is unavailable.
    fn complete_accounts(
        &self,
        _owner: &AdmittedOwner<'_>,
        _rows: &[PublicAccountRow],
    ) -> Result<Vec<PublicAccountMetadata>, AccountProjectionError> {
        Err(AccountProjectionError)
    }

    fn complete_list(
        &self,
        owner: &AdmittedOwner<'_>,
        rows: &[ConversationListRow],
    ) -> Result<Vec<ListRowEnrichment>, ListEffectError>;
}

#[derive(Debug)]
pub(crate) struct ListEffectError;

#[derive(Debug)]
pub(crate) struct ListRowEnrichment {
    pub(crate) conversation_id: String,
    pub(crate) placeholder_replacement: Option<String>,
    pub(crate) analysis_policy: Value,
}

#[derive(Debug, PartialEq, Eq)]
struct ListQuery {
    source: Option<String>,
    exact_source: bool,
    account_ref: Option<String>,
    conversation_ids: Option<Vec<String>>,
}

fn parse_list_query(pairs: &[(&str, &str)]) -> Result<ListQuery, &'static str> {
    // Python parse_qs default discards blank values for the general query.
    let first = |key| {
        pairs
            .iter()
            .find(|(k, v)| *k == key && !v.is_empty())
            // Python str.strip also treats U+001C–U+001F as whitespace.
            // Other Unicode property-version differences still require parity review.
            .map(|(_, v)| {
                v.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'))
            })
            .unwrap_or("")
    };
    let source = first("source").to_lowercase();
    let exact_source = matches!(
        first("exact_source").to_lowercase().as_str(),
        "1" | "true" | "yes"
    );
    let account = first("account_ref");
    if account.chars().count() > 128 {
        return Err("invalid account_ref");
    }
    // The folder query uses keep_blank_values=True and dedups in order.
    let mut raw = pairs.iter().filter(|(k, _)| *k == "conversation_ids");
    let ids = if let Some((_, value)) = raw.next() {
        if raw.next().is_some() {
            return Err("invalid conversation_ids");
        }
        let mut ids = Vec::new();
        for id in value.split(',') {
            if id.is_empty()
                || id.chars().count() > 128
                || !id
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | '-'))
            {
                return Err("invalid conversation_ids");
            }
            if !ids.iter().any(|existing| existing == id) {
                ids.push(id.to_owned());
            }
            if ids.len() > 100 {
                return Err("invalid conversation_ids");
            }
        }
        Some(ids)
    } else {
        None
    };
    Ok(ListQuery {
        source: (!source.is_empty()).then_some(source),
        exact_source,
        account_ref: (!account.is_empty()).then(|| account.to_owned()),
        conversation_ids: ids,
    })
}

/// urllib.parse.unquote after path prefix/suffix removal and slash stripping.
/// The already parsed path is not a request target, and '+' is literal here.
fn decoded_phone_id(path: &str) -> Option<String> {
    if !path.ends_with("/phone-history") {
        return None;
    }
    let without_prefix = path.strip_prefix("/v1/conversations/")?;
    // Python performs removeprefix then removesuffix (which can overlap the
    // original prefix for /v1/conversations/phone-history).
    let raw = without_prefix
        .strip_suffix("/phone-history")
        .unwrap_or(without_prefix)
        .trim_matches('/');
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(a), Some(b)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                decoded.push((a * 16 + b) as u8);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    Some(String::from_utf8_lossy(&decoded).into_owned())
}

fn error(status: u16, reason: &str) -> OwnerGetReply {
    OwnerGetReply::Handled {
        status,
        body: json!({"error":reason}),
    }
}
fn unavailable() -> OwnerGetReply {
    error(500, "conversation list unavailable")
}
fn placeholder(preview: &str) -> bool {
    preview.starts_with('[') && preview.ends_with(']')
}

fn project_list(
    rows: Vec<ConversationListRow>,
    enrichment: Vec<ListRowEnrichment>,
) -> OwnerGetReply {
    // Validate all correlations and finite stored times before returning any row.
    if rows.len() != enrichment.len()
        || rows.iter().zip(&enrichment).any(|(row, extra)| {
            row.id != extra.conversation_id
                || !extra.analysis_policy.is_object()
                || (extra.placeholder_replacement.is_some()
                    && !placeholder(row.preview.as_deref().unwrap_or("")))
                || !row.updated_at.is_finite()
                || [row.last_at, row.unread_observed_at, row.account_last_at]
                    .into_iter()
                    .flatten()
                    .any(|v| !v.is_finite())
        })
    {
        return unavailable();
    }
    let projected:Vec<_> = rows.into_iter().zip(enrichment).map(|(row, extra)| {
        let preview = row.preview.as_deref().unwrap_or("");
        let preview = if placeholder(preview) { extra.placeholder_replacement.as_deref().filter(|s| !s.is_empty()).unwrap_or(preview) } else { preview };
        let preview: String = preview.chars().take(4096).collect();
        json!({"id":row.id,"source":row.source,"sender":row.sender,"identity_id":row.identity_id,
            "updated_at":row.updated_at,"account_ref":row.account_ref,"peer_id":row.peer_id,
            "preview":preview,"last_at":row.last_at,"unread_count":row.unread_count,"unread_source":row.unread_source,
            "unread_observed_at":row.unread_observed_at,"display_name":row.display_name,"account_last_at":row.account_last_at,
            "analysis_policy":extra.analysis_policy})
    }).collect();
    OwnerGetReply::Handled {
        status: 200,
        body: json!({"conversations":projected}),
    }
}

/// `path` is the parsed, not yet percent-decoded path (like urlparse.path), and
/// `decoded_query` contains all decoded pairs including empty values. Only the listed
/// actual paths are supported. The complete legacy URL parser and full Unicode
/// database-version parity still require integrated runtime acceptance.
pub(crate) fn route_owner_get<'a>(
    store: &ReadStore,
    admission: &impl OwnerGetAdmission<'a>,
    list_effects: &impl ConversationListEffects,
    phone_effects: &impl PhoneHistoryEffects,
    method: &str,
    path: &str,
    decoded_query: &[(&str, &str)],
) -> OwnerGetReply {
    if method != "GET" {
        return OwnerGetReply::Unhandled;
    }
    if path == "/v1/accounts" {
        let access = match admission.admit_accounts_route(decoded_query) {
            Ok(access) => access,
            Err(OwnerReadError::Denied) => return error(403, "forbidden"),
            Err(OwnerReadError::ReadCapabilityDisabled) => {
                return error(403, "read_capability_disabled")
            }
            Err(_) => return owner_accounts_projection::unavailable(),
        };
        return owner_accounts_projection::account_projection(store, access, |owner, rows| {
            list_effects.complete_accounts(owner, rows)
        });
    }
    if path == "/v1/preferences/reading" {
        let owner = match admission.admit_reading_preference(decoded_query) {
            Ok(owner) => owner,
            Err(OwnerReadError::Denied) => return error(403, "forbidden"),
            Err(OwnerReadError::ReadCapabilityDisabled) => {
                return error(403, "read_capability_disabled")
            }
            Err(_) => return error(500, "reading preference unavailable"),
        };
        // Query values cannot select another owner or an arbitrary preference.
        return match owner_reading_preference::read_auto_read(store, owner) {
            Ok(auto_read) => OwnerGetReply::Handled {
                status: 200,
                body: json!({"auto_read": auto_read}),
            },
            Err(_) => error(500, "reading preference unavailable"),
        };
    }
    if path == "/v1/preferences/ai" {
        let owner = match admission.admit_ai_preference(decoded_query) {
            Ok(owner) => owner,
            Err(OwnerReadError::Denied) => return error(403, "forbidden"),
            Err(OwnerReadError::ReadCapabilityDisabled) => {
                return error(403, "read_capability_disabled")
            }
            Err(_) => return error(500, "AI preference unavailable"),
        };
        return match owner_ai_preference::read_paused(store, owner) {
            Ok(paused) => OwnerGetReply::Handled {
                status: 200,
                body: json!({"paused": paused}),
            },
            Err(_) => error(500, "AI preference unavailable"),
        };
    }
    if path == "/v1/conversations" {
        let owner = match admission.admit_conversation_list(decoded_query) {
            Ok(owner) => owner,
            Err(OwnerReadError::ReadCapabilityDisabled) => {
                return error(403, "read_capability_disabled")
            }
            Err(OwnerReadError::Denied) => return error(403, "forbidden"),
            Err(_) => return unavailable(),
        };
        let query = match parse_list_query(decoded_query) {
            Ok(q) => q,
            Err(reason) => return error(400, reason),
        };
        let rows = match store.conversations(
            owner,
            query.source.as_deref(),
            query.exact_source,
            100,
            query.account_ref.as_deref(),
            query.conversation_ids.as_deref(),
        ) {
            Ok(rows) => rows,
            Err(_) => return unavailable(),
        };
        let enrichment = match list_effects.complete_list(owner, &rows) {
            Ok(out) => out,
            Err(_) => return unavailable(),
        };
        return project_list(rows, enrichment);
    }
    if path.starts_with("/v1/conversations/") && path.ends_with("/phone-history") {
        let owner = match admission.admit_phone_route(path, decoded_query) {
            Ok(owner) => owner,
            Err(OwnerReadError::ReadCapabilityDisabled) => {
                return error(403, "read_capability_disabled")
            }
            Err(OwnerReadError::Denied) => return error(403, "forbidden"),
            Err(_) => return error(500, "phone history unavailable"),
        };
        // Do not unquote or allocate a decoded ID until the raw route gate passed.
        let Some(id) = decoded_phone_id(path) else {
            return error(500, "phone history unavailable");
        };
        let bound = PhoneBoundAdmission { admission, owner };
        let reply = handle_owner_phone_history(store, &bound, phone_effects, &id, decoded_query);
        return OwnerGetReply::Handled {
            status: reply.status,
            body: reply.body,
        };
    }
    OwnerGetReply::Unhandled
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone_history_handler::{PhoneAudioOutput, PhoneHistoryEffectError};
    use rusqlite::Connection;
    use std::cell::Cell;

    struct Gate<'a> {
        owner: &'a AdmittedOwner<'a>,
        decoded_owner: Option<&'a AdmittedOwner<'a>>,
        enabled: bool,
        raw_phone_calls: Cell<u32>,
        decoded_phone_calls: Cell<u32>,
    }
    impl<'a> OwnerReadAdmission<'a> for Gate<'a> {
        fn admit_owner_read(
            &self,
            request: &OwnerReadRequest<'_>,
        ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
            self.decoded_phone_calls
                .set(self.decoded_phone_calls.get() + 1);
            if !self.enabled {
                return Err(OwnerReadError::ReadCapabilityDisabled);
            }
            match request {
                OwnerReadRequest::PhoneHistory {
                    conversation_id: "old",
                    ..
                } => Ok(self.decoded_owner.unwrap_or(self.owner)),
                _ => Err(OwnerReadError::Denied),
            }
        }
    }
    impl<'a> OwnerGetAdmission<'a> for Gate<'a> {
        fn admit_conversation_list(
            &self,
            _: &[(&str, &str)],
        ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
            if self.enabled {
                Ok(self.owner)
            } else {
                Err(OwnerReadError::ReadCapabilityDisabled)
            }
        }
        fn admit_phone_route(
            &self,
            _: &str,
            _: &[(&str, &str)],
        ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
            self.raw_phone_calls.set(self.raw_phone_calls.get() + 1);
            if self.enabled {
                Ok(self.owner)
            } else {
                Err(OwnerReadError::ReadCapabilityDisabled)
            }
        }
    }
    struct Effects {
        list_calls: Cell<u32>,
        phone_calls: Cell<u32>,
        corrupt: bool,
    }
    impl ConversationListEffects for Effects {
        fn complete_list(
            &self,
            owner: &AdmittedOwner<'_>,
            rows: &[ConversationListRow],
        ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
            assert_eq!(owner.user_id(), "fixture-a");
            self.list_calls.set(self.list_calls.get() + 1);
            Ok(rows
                .iter()
                .map(|row| ListRowEnrichment {
                    conversation_id: if self.corrupt {
                        "foreign".into()
                    } else {
                        row.id.clone()
                    },
                    placeholder_replacement: Some("fixture replacement".into()),
                    analysis_policy: json!({"fixture":true}),
                })
                .collect())
        }
    }
    impl PhoneHistoryEffects for Effects {
        fn complete_conversation_and_audio(
            &self,
            owner: &AdmittedOwner<'_>,
            id: &str,
            rows: &[Value],
        ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
            assert_eq!(owner.user_id(), "fixture-a");
            assert_eq!(id, "old");
            self.phone_calls.set(self.phone_calls.get() + 1);
            Ok(rows
                .iter()
                .map(|row| PhoneAudioOutput {
                    message_id: row["message_id"].as_str().unwrap().into(),
                    call_audio: None,
                })
                .collect())
        }
    }
    fn effects(corrupt: bool) -> Effects {
        Effects {
            list_calls: Cell::new(0),
            phone_calls: Cell::new(0),
            corrupt,
        }
    }
    #[test]
    fn decoded_route_and_query_edges() {
        for (raw, expected) in [
            (
                "/v1/conversations//old%2Fpart+%FF//phone-history",
                "old/part+�",
            ),
            ("/v1/conversations/%252F/phone-history", "%2F"),
            ("/v1/conversations/%GZ/phone-history", "%GZ"),
            ("/v1/conversations/phone-history", "phone-history"),
        ] {
            assert_eq!(decoded_phone_id(raw).as_deref(), Some(expected));
        }
        assert_eq!(
            parse_list_query(&[("source", "\u{001c}Mail\u{001f}")])
                .unwrap()
                .source
                .as_deref(),
            Some("mail")
        );
        let q = parse_list_query(&[
            ("source", ""),
            ("source", " Mail "),
            ("exact_source", "YES"),
            ("account_ref", " account "),
            ("conversation_ids", "a,b,a"),
        ])
        .unwrap();
        assert_eq!(
            q,
            ListQuery {
                source: Some("mail".into()),
                exact_source: true,
                account_ref: Some("account".into()),
                conversation_ids: Some(vec!["a".into(), "b".into()])
            }
        );
        for pairs in [
            vec![("conversation_ids", "")],
            vec![("conversation_ids", "a"), ("conversation_ids", "b")],
            vec![("conversation_ids", "a/b")],
        ] {
            assert_eq!(parse_list_query(&pairs), Err("invalid conversation_ids"));
        }
    }
    #[test]
    fn admitted_route_list_and_phone_require_real_scoped_store_and_effects() {
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let yes = Gate {
            owner: &owner,
            decoded_owner: None,
            enabled: true,
            raw_phone_calls: Cell::new(0),
            decoded_phone_calls: Cell::new(0),
        };
        let no = Gate {
            owner: &owner,
            decoded_owner: None,
            enabled: false,
            raw_phone_calls: Cell::new(0),
            decoded_phone_calls: Cell::new(0),
        };
        let e = effects(false);
        let blank = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        assert_eq!(
            route_owner_get(
                &blank,
                &no,
                &e,
                &e,
                "GET",
                "/v1/conversations",
                &[("conversation_ids", "")]
            ),
            error(403, "read_capability_disabled")
        );
        assert_eq!(
            route_owner_get(
                &blank,
                &yes,
                &e,
                &e,
                "GET",
                "/v1/conversations",
                &[("conversation_ids", "")]
            ),
            error(400, "invalid conversation_ids")
        );
        assert_eq!(
            route_owner_get(&blank, &yes, &e, &e, "GET", "/v1/conversations", &[]),
            unavailable()
        );
        assert_eq!(
            route_owner_get(&blank, &yes, &e, &e, "POST", "/v1/conversations", &[]),
            OwnerGetReply::Unhandled
        );
        assert_eq!(
            route_owner_get(&blank, &yes, &e, &e, "GET", "/v1/conversations/id", &[]),
            OwnerGetReply::Unhandled
        );
        assert_eq!(e.list_calls.get(), 0);
        // Malformed percent input plus invalid query cannot get to decoded
        // admission, SQL or enrichment on raw route denial.
        assert_eq!(
            route_owner_get(
                &blank,
                &no,
                &e,
                &e,
                "GET",
                "/v1/conversations/%FF%GZ/phone-history",
                &[]
            ),
            error(403, "read_capability_disabled")
        );
        assert_eq!(no.raw_phone_calls.get(), 1);
        assert_eq!(no.decoded_phone_calls.get(), 0);
        assert_eq!(e.phone_calls.get(), 0);
        let other = AdmittedOwner::from_admission("fixture-b").unwrap();
        let mismatched = Gate {
            owner: &owner,
            decoded_owner: Some(&other),
            enabled: true,
            raw_phone_calls: Cell::new(0),
            decoded_phone_calls: Cell::new(0),
        };
        assert_eq!(
            route_owner_get(
                &blank,
                &mismatched,
                &e,
                &e,
                "GET",
                "/v1/conversations/old/phone-history",
                &[]
            ),
            error(403, "forbidden")
        );
        assert_eq!(mismatched.raw_phone_calls.get(), 1);
        assert_eq!(mismatched.decoded_phone_calls.get(), 1);
        assert_eq!(e.phone_calls.get(), 0);
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/phone_history_response.sql"))
            .unwrap();
        let phone = ReadStore { connection };
        let reply = route_owner_get(
            &phone,
            &yes,
            &e,
            &e,
            "GET",
            "/v1/conversations/%6Fld/phone-history",
            &[("before", "m3"), ("limit", "2")],
        );
        assert!(matches!(reply, OwnerGetReply::Handled { status: 200, .. }));
        assert_eq!(e.phone_calls.get(), 1);
        assert_eq!(yes.raw_phone_calls.get(), 1);
        assert_eq!(yes.decoded_phone_calls.get(), 1);
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/owner_read_router.sql"))
            .unwrap();
        let list = ReadStore { connection };
        let params = [
            ("source", "telegram"),
            ("account_ref", "telegram:10"),
            ("conversation_ids", "same"),
        ];
        let reply = route_owner_get(&list, &yes, &e, &e, "GET", "/v1/conversations", &params);
        let OwnerGetReply::Handled { status: 200, body } = reply else {
            panic!("list failed")
        };
        assert_eq!(body["conversations"].as_array().unwrap().len(), 1);
        assert_eq!(body["conversations"][0]["id"], "same");
        assert_eq!(body["conversations"][0]["sender"], "local");
        assert_eq!(body["conversations"][0]["preview"], "fixture replacement");
        assert_eq!(e.list_calls.get(), 1);
        let bad = effects(true);
        assert_eq!(
            route_owner_get(&list, &yes, &bad, &e, "GET", "/v1/conversations", &params),
            unavailable()
        );
    }
}
