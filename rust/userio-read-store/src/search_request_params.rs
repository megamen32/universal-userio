//! Private parameter stage for the existing GET /v1/search.
//! A trusted pre-admitted direct owner and immutable decoded query decision
//! are mandatory. No principal creation, search execution or fallback.
//! This accepts only the indexed-text message slice after complete legacy
//! syntax validation; other valid legacy modes/scopes are explicitly unsupported.

use crate::{read_contract::decimal, AdmittedOwner};
use unicode_general_category::{get_general_category, GeneralCategory};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SearchRequestError {
    Denied,
    ReadDisabled,
    InvalidAccountRef,
    InvalidMatchType,
    InvalidOffset,
    InvalidConversationIds,
    InvalidScope,
    InvalidMode,
    UnsupportedSource,
    UnsupportedAccountRef,
    UnsupportedOffset,
    UnsupportedScopeOrMode,
}

impl SearchRequestError {
    pub(crate) fn response(self) -> (u16, &'static str) {
        use SearchRequestError::*;
        match self {
            Denied => (403, "forbidden"),
            ReadDisabled => (403, "read_capability_disabled"),
            InvalidAccountRef => (400, "invalid account_ref"),
            InvalidMatchType => (400, "invalid match_type"),
            InvalidOffset => (400, "invalid offset"),
            InvalidConversationIds => (400, "invalid conversation_ids"),
            InvalidScope => (400, "invalid scope"),
            InvalidMode => (400, "invalid mode"),
            UnsupportedSource
            | UnsupportedAccountRef
            | UnsupportedOffset
            | UnsupportedScopeOrMode => (503, "search scope or mode unavailable"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SearchMatchType {
    All,
    Exact,
    Fuzzy,
}

/// Exact query already admitted for this direct owner by the existing authority.
/// Not constructible from a request user_id; the caller must supply existing
/// verified operation/route admission and capability decision.
pub(crate) struct VerifiedSearchQuery<'a, 'r> {
    pub(crate) owner: &'a AdmittedOwner<'a>,
    pub(crate) read: bool,
    pub(crate) decoded_query: &'r [(&'r str, &'r str)],
}

pub(crate) struct PreparedTextMessageSearch<'a, 'r> {
    pub(crate) owner: &'a AdmittedOwner<'a>,
    pub(crate) text: &'r str,
    pub(crate) source: Option<String>,
    pub(crate) account_ref: Option<&'r str>,
    pub(crate) conversation_ids: Option<Vec<&'r str>>,
    pub(crate) limit: u16,
    pub(crate) offset: i64,
    pub(crate) match_type: SearchMatchType,
}

pub(super) fn python_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

pub(super) fn alnum(ch: char) -> bool {
    use GeneralCategory::*;
    matches!(
        get_general_category(ch),
        UppercaseLetter
            | LowercaseLetter
            | TitlecaseLetter
            | ModifierLetter
            | OtherLetter
            | DecimalNumber
            | LetterNumber
            | OtherNumber
    )
}

/// Parse Python int syntax, retaining only magnitude up to i64::MAX + 1.
/// Count digits separately: Python 3.12 default int conversion limit is 4300.
/// Unlike str.strip, int does not accept U+001C..001F around the digits.
pub(super) fn integer(raw: &str) -> Option<(bool, u64)> {
    const SATURATED: u64 = i64::MAX as u64 + 1;
    let text = raw.trim();
    let (negative, digits) = if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else {
        (false, text.strip_prefix('+').unwrap_or(text))
    };
    let (mut value, mut count, mut after_digit) = (0_u64, 0_usize, false);
    for ch in digits.chars() {
        if let Some(digit) = decimal(ch) {
            count += 1;
            if count > 4300 {
                return None;
            }
            value = value
                .saturating_mul(10)
                .saturating_add(u64::from(digit))
                .min(SATURATED);
            after_digit = true;
        } else if ch == '_' && after_digit {
            after_digit = false;
        } else {
            return None;
        }
    }
    (count != 0 && after_digit).then_some((negative, value))
}

fn bounded_limit(raw: &str) -> u16 {
    match integer(raw) {
        Some((true, _)) => 1,
        Some((false, value)) => value.clamp(1, 500) as u16,
        None => 100,
    }
}

fn first<'r>(query: &[(&'r str, &'r str)], name: &str, default: &'r str) -> &'r str {
    // Existing ordinary parse_qs ignores blank values, retains duplicate
    // order, and route accesses only the first value.
    query
        .iter()
        .find_map(|(key, value)| (*key == name && !value.is_empty()).then_some(*value))
        .unwrap_or(default)
}

// Common legacy syntax checks; not a route decision. Both exact text and
// dormant semantic message validation apply their own supported-mode gate.
struct SearchSyntax<'r> {
    text: &'r str,
    source: &'r str,
    account: &'r str,
    limit: u16,
    match_type: SearchMatchType,
    negative: bool,
    magnitude: u64,
    raw_ids: Vec<&'r str>,
    scope: &'r str,
    mode: &'r str,
}

fn parse_search_syntax<'r>(
    query: &'r [(&'r str, &'r str)],
) -> Result<SearchSyntax<'r>, SearchRequestError> {
    use SearchRequestError::*;
    let text = python_strip(first(query, "q", ""));
    let source = python_strip(first(query, "source", ""));
    let account = python_strip(first(query, "account_ref", ""));
    if account.chars().count() > 128 {
        return Err(InvalidAccountRef);
    }
    let limit = bounded_limit(first(query, "limit", "100"));
    let match_type = match first(query, "match_type", "all") {
        "all" => SearchMatchType::All,
        "exact" => SearchMatchType::Exact,
        "fuzzy" => SearchMatchType::Fuzzy,
        _ => return Err(InvalidMatchType),
    };
    let (negative, magnitude) = integer(first(query, "offset", "0")).ok_or(InvalidOffset)?;
    let raw_ids: Vec<_> = first(query, "conversation_ids", "")
        .split(',')
        .filter(|id| !id.is_empty())
        .collect();
    if raw_ids.len() > 100
        || raw_ids.iter().any(|id| {
            id.chars().count() > 128
                || !id
                    .chars()
                    .all(|ch| alnum(ch) || matches!(ch, '_' | ':' | '-' | '.'))
        })
    {
        return Err(InvalidConversationIds);
    }
    let scope = first(query, "scope", "conversation");
    if !matches!(scope, "conversation" | "message") {
        return Err(InvalidScope);
    }
    let mode = first(
        query,
        "mode",
        if scope == "message" { "hybrid" } else { "text" },
    );
    if !matches!(mode, "text" | "semantic" | "hybrid") {
        return Err(InvalidMode);
    }

    Ok(SearchSyntax {
        text,
        source,
        account,
        limit,
        match_type,
        negative,
        magnitude,
        raw_ids,
        scope,
        mode,
    })
}

// Shared supported subset checks, after the caller's exact mode gate.
fn supported_message_parts(
    syntax: SearchSyntax<'_>,
) -> Result<(Option<String>, Option<&str>, Option<Vec<&str>>, u16, i64), SearchRequestError> {
    use SearchRequestError::*;
    let SearchSyntax {
        source,
        account,
        limit,
        negative,
        magnitude,
        raw_ids,
        ..
    } = syntax;
    if !source.is_ascii() || source.len() > 256 || source.contains('\0') {
        return Err(UnsupportedSource);
    }
    if account.contains('\0') {
        return Err(UnsupportedAccountRef);
    }
    let offset = if negative {
        0
    } else {
        i64::try_from(magnitude).map_err(|_| UnsupportedOffset)?
    };
    Ok((
        (!source.is_empty()).then(|| source.to_ascii_lowercase()),
        (!account.is_empty()).then_some(account),
        (!raw_ids.is_empty()).then_some(raw_ids),
        limit.min(200),
        offset,
    ))
}

pub(crate) fn prepare_text_message_search<'a, 'r>(
    fact: VerifiedSearchQuery<'a, 'r>,
    query: &'r [(&'r str, &'r str)],
) -> Result<PreparedTextMessageSearch<'a, 'r>, SearchRequestError> {
    use SearchRequestError::*;
    if fact.decoded_query != query {
        return Err(Denied);
    }
    if !fact.read {
        return Err(ReadDisabled);
    }

    let syntax = parse_search_syntax(query)?;
    if syntax.scope != "message" || syntax.mode != "text" {
        return Err(UnsupportedScopeOrMode);
    }
    let text = syntax.text;
    let match_type = syntax.match_type;
    let (source, account_ref, conversation_ids, limit, offset) = supported_message_parts(syntax)?;
    Ok(PreparedTextMessageSearch {
        owner: fact.owner,
        text,
        source,
        account_ref,
        conversation_ids,
        limit,
        offset,
        match_type,
    })
}

/// Actual direct HTTP message option subset after its retained owner/read
/// admission. Its query syntax/defaults are not the MCP argument grammar.
pub(crate) fn prepare_rest_message_search<'a,'r>(
    fact:VerifiedSearchQuery<'a,'r>, query:&'r[(&'r str,&'r str)],
)->Result<(PreparedTextMessageSearch<'a,'r>,bool),SearchRequestError>{
    use SearchRequestError::*;
    if fact.decoded_query!=query{return Err(Denied);}
    if !fact.read{return Err(ReadDisabled);}
    let syntax=parse_search_syntax(query)?;
    if syntax.scope!="message"||!matches!(syntax.mode,"text"|"hybrid"){
        return Err(UnsupportedScopeOrMode);
    }
    let hybrid=syntax.mode=="hybrid";
    let text=syntax.text;
    let match_type=syntax.match_type;
    let (source,account_ref,conversation_ids,limit,offset)=supported_message_parts(syntax)?;
    Ok((PreparedTextMessageSearch{owner:fact.owner,text,source,account_ref,conversation_ids,limit,offset,match_type},hybrid))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SemanticMessageMode {
    Semantic,
    Hybrid,
}

/// Validated ordinary message search syntax only. No owner, credential,
/// provider readiness, query grant or executable request in this value.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct SemanticMessageParameters {
    pub(crate) mode: SemanticMessageMode,
    pub(crate) has_query_terms: bool,
    pub(crate) source: Option<String>,
    pub(crate) account_ref: Option<String>,
    pub(crate) conversation_ids: Vec<String>,
    pub(crate) limit: u16,
    pub(crate) offset: i64,
    pub(crate) match_type: SearchMatchType,
}

pub(crate) fn prepare_semantic_message_parameters<'a, 'r>(
    fact: VerifiedSearchQuery<'a, 'r>,
    query: &'r [(&'r str, &'r str)],
) -> Result<SemanticMessageParameters, SearchRequestError> {
    use SearchRequestError::*;
    if fact.decoded_query != query {
        return Err(Denied);
    }
    if !fact.read {
        return Err(ReadDisabled);
    }
    let syntax = parse_search_syntax(query)?;
    if syntax.scope != "message" {
        return Err(UnsupportedScopeOrMode);
    }
    let mode = match syntax.mode {
        "semantic" => SemanticMessageMode::Semantic,
        "hybrid" => SemanticMessageMode::Hybrid,
        _ => return Err(UnsupportedScopeOrMode),
    };
    let match_type = syntax.match_type;
    // Legacy normalize(query)[:256] and no semantic query for fewer than 2
    // normalized characters. Keep only the boolean, not the query content.
    let normalized = userio_core::search_raw_normalize::normalize_search_text(syntax.text);
    let has_query_terms =
        normalized.chars().take(256).count() >= 2 && normalized.split_whitespace().next().is_some();
    let (source, account_ref, conversation_ids, limit, offset) = supported_message_parts(syntax)?;
    Ok(SemanticMessageParameters {
        mode,
        has_query_terms,
        source,
        account_ref: account_ref.map(str::to_owned),
        conversation_ids: conversation_ids
            .unwrap_or_default()
            .into_iter()
            .map(str::to_owned)
            .collect(),
        limit,
        offset,
        match_type,
    })
}

// Pure extraction from caller-owned ordered decoded query pairs. No
// retained request getter; the actual semantic mode proof checks the same
// pairs before use.
pub(crate) fn first_stripped_search_query<'r>(query: &'r [(&'r str, &'r str)]) -> &'r str {
    python_strip(first(query, "q", ""))
}

/// Reuse the exact ordered semantic syntax boundary, including the first
/// q value and legacy strip behavior. Produce only an opaque body shape;
/// no raw query getter or effect. The retained caller supplies selected
/// model metadata, never a request-supplied model or owner.
pub(crate) fn prepare_semantic_embedding_request_shape<'a, 'r>(
    fact: VerifiedSearchQuery<'a, 'r>,
    query: &'r [(&'r str, &'r str)],
    selected_model: &str,
) -> Result<userio_core::semantic_embedding_request::SemanticEmbeddingQueryShape, SearchRequestError>
{
    let parameters = prepare_semantic_message_parameters(fact, query)?;
    if !parameters.has_query_terms {
        return Err(SearchRequestError::UnsupportedScopeOrMode);
    }
    let text = first_stripped_search_query(query);
    userio_core::semantic_embedding_request::single_query_embedding_shape(selected_model, text)
        .ok_or(SearchRequestError::UnsupportedScopeOrMode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn exact_existing_supported_parser_and_explicit_refusals() {
        let cases: Value = Value::Array(
            [
                include_str!("../tests/fixtures/search_request_params.json"),
                include_str!("../tests/fixtures/search_request_params_pagination.json"),
                include_str!("../tests/fixtures/search_request_params_scope.json"),
            ]
            .into_iter()
            .flat_map(|fixture| serde_json::from_str::<Vec<Value>>(fixture).unwrap())
            .collect(),
        );
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        for case in cases.as_array().unwrap() {
            let query: Vec<_> = case["pairs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
                .collect();
            let fact = VerifiedSearchQuery {
                owner: &owner,
                read: case["read"].as_bool().unwrap(),
                decoded_query: &query,
            };
            let got = match prepare_text_message_search(fact, &query) {
                Ok(params) => {
                    assert!(std::ptr::eq(params.owner, &owner));
                    json!({"text":params.text,"source":params.source,"account_ref":params.account_ref,
                        "conversation_ids":params.conversation_ids.unwrap_or_default(),
                        "limit":params.limit,"offset":params.offset,
                        "match_type":match params.match_type {SearchMatchType::All=>"all",SearchMatchType::Exact=>"exact",SearchMatchType::Fuzzy=>"fuzzy"},
                        "scope":"message","mode":"text"})
                }
                Err(error) => {
                    let (status, error) = error.response();
                    json!({"status":status,"error":error})
                }
            };
            assert_eq!(got, case["native_expected"], "{}", case["name"]);
        }
    }

    #[test]
    fn exact_decoded_binding_precedes_any_parameter_parse() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let query = [("scope", "message"), ("mode", "text")];
        let fact = VerifiedSearchQuery {
            owner: &owner,
            read: true,
            decoded_query: &query,
        };
        assert_eq!(
            prepare_text_message_search(
                fact,
                &[("scope", "message"), ("mode", "text"), ("q", "other")]
            )
            .err(),
            Some(SearchRequestError::Denied)
        );
    }

    #[test]
    fn opaque_embedding_shape_from_exact_first_query_and_semantic_gate() {
        let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
        let pairs = [
            ("scope", "message"),
            ("mode", "semantic"),
            ("q", "  First Fixture  "),
            ("q", "ignored"),
            ("model", "foreign-model"),
        ];
        let shape = prepare_semantic_embedding_request_shape(
            VerifiedSearchQuery {
                owner: &owner,
                read: true,
                decoded_query: &pairs,
            },
            &pairs,
            "Qwen3-Embedding-fixture",
        )
        .unwrap();
        assert!(
            shape
                == userio_core::semantic_embedding_request::single_query_embedding_shape(
                    "Qwen3-Embedding-fixture",
                    "First Fixture"
                )
                .unwrap()
        );
        let other = [
            ("scope", "message"),
            ("mode", "semantic"),
            ("q", "different"),
        ];
        assert_eq!(
            prepare_semantic_embedding_request_shape(
                VerifiedSearchQuery {
                    owner: &owner,
                    read: true,
                    decoded_query: &pairs
                },
                &other,
                "fixture-model"
            )
            .err(),
            Some(SearchRequestError::Denied)
        );
        let blank = [("scope", "message"), ("mode", "semantic"), ("q", " ")];
        assert_eq!(
            prepare_semantic_embedding_request_shape(
                VerifiedSearchQuery {
                    owner: &owner,
                    read: true,
                    decoded_query: &blank
                },
                &blank,
                "fixture-model"
            )
            .err(),
            Some(SearchRequestError::UnsupportedScopeOrMode)
        );
    }
}
