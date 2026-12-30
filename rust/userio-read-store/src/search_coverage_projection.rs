//! Pure direct-owner message-search coverage response, not a count query,
//! settings reader, cache, index completeness proof or authorization.
//! All counts/configuration/cache facts are independently supplied from the
//! existing admitted owner boundary. Never derive them from returned hits.

use crate::AdmittedOwner;
use serde_json::{json, Value};

const MAX_EXACT_FLOAT_INT: u64 = 1 << 53;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoverageConfiguration<'a> {
    Unverified,
    NotConfigured,
    Configured { fingerprint: &'a str },
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoverageAge {
    Fresh,
    Cached(u8),
}
pub(crate) struct TextCoverageFacts<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: Option<&'a str>,
    pub(crate) messages: u64,
    pub(crate) conversations: u64,
    pub(crate) age: CoverageAge,
}
pub(crate) struct SemanticCoverageFacts<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    /// Exact conversation scope, including order and duplicates.
    /// Empty is the existing whole-owner status, never a delegated grant.
    pub(crate) scope: &'a [&'a str],
    pub(crate) checkpoint: u64,
    pub(crate) max_rowid: u64,
    pub(crate) live: u64,
    pub(crate) indexed: u64,
    pub(crate) chunks: u64,
    pub(crate) pending: u64,
    pub(crate) errors: u64,
    pub(crate) partial: u64,
    pub(crate) age: CoverageAge,
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CoverageUnavailable;

fn fingerprint(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid_scope(scope: &[&str]) -> bool {
    scope.len() <= 100
        && scope.iter().all(|id| {
            !id.is_empty()
                && !id.contains('\0')
                && id.chars().count() <= 128
                && id.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
                    == *id
        })
}
fn age(mut output: Value, fact: CoverageAge) -> Result<Value, CoverageUnavailable> {
    match fact {
        CoverageAge::Fresh => (),
        CoverageAge::Cached(seconds) if seconds < 30 => {
            output["age_seconds"] = json!(seconds);
        }
        CoverageAge::Cached(_) => return Err(CoverageUnavailable),
    }
    Ok(output)
}

fn project_semantic(
    owner: &AdmittedOwner<'_>,
    fingerprint: &str,
    scope: &[&str],
    facts: &SemanticCoverageFacts<'_>,
) -> Result<Value, CoverageUnavailable> {
    if facts.owner!=owner.user_id() || facts.fingerprint!=fingerprint || facts.scope!=scope
        || [facts.checkpoint,facts.max_rowid,facts.live,facts.indexed,facts.chunks,
            facts.pending,facts.errors,facts.partial].into_iter().any(|x|x>i64::MAX as u64)
        // Conservative bound: integer-to-f64 conversions stay exact. No
        // rounded approximation for counter sizes outside this candidate.
        || facts.live>MAX_EXACT_FLOAT_INT || facts.indexed>MAX_EXACT_FLOAT_INT
    {
        return Err(CoverageUnavailable);
    }
    // Python round(ratio,4) uses nearest decimal, ties-even on the actual
    // binary float. Formatting to four decimal places avoids double-rounding
    // a scaled binary product; parse back to the same JSON number.
    let ratio = if facts.live == 0 {
        0.0
    } else {
        format!("{:.4}", facts.indexed as f64 / facts.live as f64)
            .parse::<f64>()
            .map_err(|_| CoverageUnavailable)?
    };
    age(
        json!({
            "checkpoint":facts.checkpoint,"max_rowid":facts.max_rowid,
            "live_messages":facts.live,"indexed_messages":facts.indexed,
            "indexed_chunks":facts.chunks,"pending":facts.pending,
            "errors":facts.errors,"partial":facts.partial,"scope_conversations":scope.len(),
            "coverage_ratio":ratio,
            "complete":facts.live!=0 && facts.indexed>=facts.live && facts.pending==0
                && facts.errors==0 && facts.partial==0
        }),
        facts.age,
    )
}

/// Exact existing keys for an already admitted direct owner. A configured
/// semantic namespace requires its own facts plus selected-scope facts when
/// requested. Unconfigured/unknown are distinct; missing data never becomes
/// zero, complete, or a text-only successful substitute.
pub(crate) fn project_search_coverage(
    owner: &AdmittedOwner<'_>,
    config: CoverageConfiguration<'_>,
    scope: &[&str],
    text: Option<&TextCoverageFacts<'_>>,
    semantic: Option<&SemanticCoverageFacts<'_>>,
    scoped: Option<&SemanticCoverageFacts<'_>>,
) -> Result<Value, CoverageUnavailable> {
    if !valid_scope(scope) {
        return Err(CoverageUnavailable);
    }
    let fp = match config {
        CoverageConfiguration::NotConfigured => None,
        CoverageConfiguration::Configured { fingerprint: fp } if fingerprint(fp) => Some(fp),
        _ => return Err(CoverageUnavailable),
    };
    let text = text.ok_or(CoverageUnavailable)?;
    if text.owner != owner.user_id()
        || text.fingerprint != fp
        || text.messages > i64::MAX as u64
        || text.conversations > i64::MAX as u64
    {
        return Err(CoverageUnavailable);
    }
    let mut result = json!({"text":age(json!({
        "messages":text.messages,"conversations":text.conversations,"exact":true
    }),text.age)?});
    match fp {
        None if semantic.is_none() && scoped.is_none() => (),
        None => return Err(CoverageUnavailable),
        Some(fp) => {
            result["semantic"] =
                project_semantic(owner, fp, &[], semantic.ok_or(CoverageUnavailable)?)?;
            if !scope.is_empty() {
                result["scope"] =
                    project_semantic(owner, fp, scope, scoped.ok_or(CoverageUnavailable)?)?;
            } else if scoped.is_some() {
                return Err(CoverageUnavailable);
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    const FP: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    fn age_fact(value: &Value) -> CoverageAge {
        value
            .as_u64()
            .map_or(CoverageAge::Fresh, |age| CoverageAge::Cached(age as u8))
    }
    fn semantic_fact<'a>(value: &Value, scope: &'a [&'a str]) -> SemanticCoverageFacts<'a> {
        let count = |name: &str| value[name].as_u64().unwrap();
        SemanticCoverageFacts {
            owner: "fixture-owner",
            fingerprint: FP,
            scope,
            checkpoint: count("checkpoint"),
            max_rowid: count("max_rowid"),
            live: count("live"),
            indexed: count("indexed"),
            chunks: count("chunks"),
            pending: count("pending"),
            errors: count("errors"),
            partial: count("partial"),
            age: age_fact(&value["age"]),
        }
    }

    #[test]
    fn exact_old_coverage_counts_scope_age_and_rounding() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/search_coverage.json")).unwrap();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        for case in cases.as_array().unwrap() {
            let configured = case["configured"].as_bool().unwrap();
            let config = if configured {
                CoverageConfiguration::Configured { fingerprint: FP }
            } else {
                CoverageConfiguration::NotConfigured
            };
            let scope: Vec<_> = case["scope"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_str().unwrap())
                .collect();
            let text = TextCoverageFacts {
                owner: "fixture-owner",
                fingerprint: configured.then_some(FP),
                messages: case["text"]["messages"].as_u64().unwrap(),
                conversations: case["text"]["conversations"].as_u64().unwrap(),
                age: age_fact(&case["text"]["age"]),
            };
            let semantic =
                (!case["semantic"].is_null()).then(|| semantic_fact(&case["semantic"], &[]));
            let scoped =
                (!case["scoped"].is_null()).then(|| semantic_fact(&case["scoped"], &scope));
            assert_eq!(
                project_search_coverage(
                    &owner,
                    config,
                    &scope,
                    Some(&text),
                    semantic.as_ref(),
                    scoped.as_ref()
                )
                .unwrap(),
                case["expected"],
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn unknown_and_mismatched_facts_refuse_entire_coverage() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let foreign = AdmittedOwner::from_admission("foreign-owner").unwrap();
        let mut text = TextCoverageFacts {
            owner: "fixture-owner",
            fingerprint: Some(FP),
            messages: 10,
            conversations: 2,
            age: CoverageAge::Fresh,
        };
        let config = CoverageConfiguration::Configured { fingerprint: FP };
        let semantic = SemanticCoverageFacts {
            owner: "fixture-owner",
            fingerprint: FP,
            scope: &[],
            checkpoint: 1,
            max_rowid: 2,
            live: 10,
            indexed: 9,
            chunks: 9,
            pending: 1,
            errors: 0,
            partial: 0,
            age: CoverageAge::Fresh,
        };
        assert!(project_search_coverage(
            &owner,
            CoverageConfiguration::Unverified,
            &[],
            Some(&text),
            Some(&semantic),
            None
        )
        .is_err());
        assert!(project_search_coverage(&owner, config, &[], None, Some(&semantic), None).is_err());
        assert!(project_search_coverage(&owner, config, &[], Some(&text), None, None).is_err());
        assert!(project_search_coverage(
            &owner,
            config,
            &["chat"],
            Some(&text),
            Some(&semantic),
            None
        )
        .is_err());
        assert!(project_search_coverage(
            &owner,
            config,
            &["chat"],
            Some(&text),
            Some(&semantic),
            Some(&semantic)
        )
        .is_err());
        assert!(
            project_search_coverage(&foreign, config, &[], Some(&text), Some(&semantic), None)
                .is_err()
        );
        text.age = CoverageAge::Cached(30);
        assert!(
            project_search_coverage(&owner, config, &[], Some(&text), Some(&semantic), None)
                .is_err()
        );
        text.age = CoverageAge::Fresh;
        text.fingerprint = None;
        assert!(
            project_search_coverage(&owner, config, &[], Some(&text), Some(&semantic), None)
                .is_err()
        );
        assert!(project_search_coverage(
            &owner,
            CoverageConfiguration::NotConfigured,
            &[],
            Some(&text),
            Some(&semantic),
            None
        )
        .is_err());
    }
}
