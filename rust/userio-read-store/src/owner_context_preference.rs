//! Private owner-scoped context settings and public model-label projection.
//! The existing verified caller must supply model configuration values
//! explicitly. No process environment read, route, auth or model invocation.

use crate::{
    context_model_labels::PublicContextModelLabels, read_contract::decimal, AdmittedOwner,
    ReadStore,
};
use rusqlite::params;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

#[path = "context_order_wire.rs"]
mod context_order_wire;
use context_order_wire::ordered_context_wire;

#[derive(Debug)]
pub(crate) enum ContextPreferenceError {
    Storage(rusqlite::Error),
    // A nonstandard legacy object which serde_json cannot parse may be
    // accepted by CPython (NaN, lone surrogates, very large numbers). Do not
    // return different flags or activate the route from an unverified parse.
    UnverifiedFlagObject,
    // CPython's configured int conversion digit limit is not a trusted fact
    // of this private adapter. Extremely long integers remain unverified.
    UnverifiedLongInteger,
    IncoherentPreferenceRows,
}

impl From<rusqlite::Error> for ContextPreferenceError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

fn clamped_integer(
    raw: Option<&str>,
    default: u32,
    maximum: u32,
) -> Result<u32, ContextPreferenceError> {
    let Some(raw) = raw else { return Ok(default) };
    // Match int(str(raw)): optional sign, decimal Unicode digits, single
    // underscores between digits, Python-compatible surrounding whitespace.
    let raw = raw.trim();
    let (negative, digits) = if let Some(rest) = raw.strip_prefix('-') {
        (true, rest)
    } else {
        (false, raw.strip_prefix('+').unwrap_or(raw))
    };
    let mut count = 0_usize;
    let mut result = 0_u32;
    let mut before_separator = false;
    for ch in digits.chars() {
        if let Some(digit) = decimal(ch) {
            count += 1;
            result = result
                .saturating_mul(10)
                .saturating_add(u32::from(digit))
                .min(maximum);
            before_separator = true;
        } else if ch == '_' && before_separator {
            before_separator = false;
        } else {
            return Ok(default);
        }
    }
    if count == 0 || !before_separator {
        return Ok(default);
    }
    if count > 4_300 {
        return Err(ContextPreferenceError::UnverifiedLongInteger);
    }
    Ok(if negative { 0 } else { result })
}

fn flags(raw: Option<&str>, defaults: &[(&str, bool)]) -> Result<Value, ContextPreferenceError> {
    let mut projected: Map<String, Value> = defaults
        .iter()
        .map(|(key, value)| ((*key).to_owned(), Value::Bool(*value)))
        .collect();
    let Some(raw) = raw else {
        return Ok(Value::Object(projected));
    };
    // Only a JSON object can contribute flags. Non-object input (valid or
    // malformed) always produced defaults in the Python getter.
    if !raw
        .trim_start_matches([' ', '\n', '\r', '\t'])
        .starts_with('{')
    {
        return Ok(Value::Object(projected));
    }
    let parsed = serde_json::from_str::<Value>(raw)
        .map_err(|_| ContextPreferenceError::UnverifiedFlagObject)?;
    if let Value::Object(object) = parsed {
        for (name, value) in object {
            if value.is_boolean() {
                projected.insert(name, value);
            }
        }
    }
    Ok(Value::Object(projected))
}

const CACHE_CHANNELS: &[(&str, bool)] = &[
    ("telegram", true),
    ("gmail", false),
    ("whatsapp", false),
    ("max", false),
    ("sms", false),
    ("chatgpt", false),
    ("vk", false),
];
const CACHE_KINDS: &[(&str, bool)] = &[
    ("direct", true),
    ("group", false),
    ("channel", false),
    ("unknown", false),
];

type Preferences = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ProjectedContextWindowLimits {
    count: u32,
    tokens: u32,
    max_count: u32,
    max_tokens: u32,
}
fn project_context_window_limits(
    raw: &Preferences,
) -> Result<ProjectedContextWindowLimits, ContextPreferenceError> {
    let field = |key| raw.get(key).map(String::as_str);
    let count = clamped_integer(field("context_message_count"), 3, 20)?;
    let tokens = clamped_integer(field("context_token_budget"), 1_000, 8_000)?;
    let max_count = count.max(clamped_integer(
        field("context_max_message_count"),
        150,
        1_000,
    )?);
    let max_tokens = 64.max(tokens).max(clamped_integer(
        field("context_max_token_budget"),
        48_000,
        100_000,
    )?);
    Ok(ProjectedContextWindowLimits {
        count,
        tokens,
        max_count,
        max_tokens,
    })
}

/// Actual fixed non-body context limits from the same existing owner read
/// snapshot. No model label or arbitrary preference lookup is needed.
pub(crate) fn read_owner_context_window_limits<'a>(
    db: &rusqlite::Connection,
    owner: &'a AdmittedOwner<'_>,
) -> Result<crate::bounded_context_metadata_window::ObservedContextLimits<'a>, ContextPreferenceError>
{
    let mut statement = db.prepare(include_str!("context_window_limits_read.sql"))?;
    let rows = statement.query_map([owner.user_id()], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut raw = Preferences::new();
    for row in rows {
        let (key, value) = row?;
        if raw.insert(key, value).is_some() {
            return Err(ContextPreferenceError::IncoherentPreferenceRows);
        }
    }
    let ProjectedContextWindowLimits {
        count,
        tokens,
        max_count,
        max_tokens,
    } = project_context_window_limits(&raw)?;
    Ok(
        crate::bounded_context_metadata_window::ObservedContextLimits {
            owner: owner.user_id(),
            message_count: i64::from(count),
            max_message_count: i64::from(max_count),
            token_budget: i64::from(tokens),
            max_token_budget: i64::from(max_tokens),
        },
    )
}

/// Same pure legacy context preference normalization for isolated summary maintenance.
pub(crate) fn project_summary_settings(
    raw: &BTreeMap<String, String>,
) -> Result<Value, ContextPreferenceError> {
    let field = |key: &str| raw.get(key).map(String::as_str);
    let summary = clamped_integer(field("summary_token_budget"), 1_200, 4_096)?;
    let summary = if summary < 64 { 1_200 } else { summary };
    let retention = clamped_integer(field("summary_retention_days"), 90, 3_650)?;
    let channels = flags(field("summary_cache_channels"), CACHE_CHANNELS)?;
    let kinds = flags(field("summary_cache_conversation_kinds"), CACHE_KINDS)?;
    Ok(
        json!({"context":{"summary_token_budget":summary,"summary_retention_days":retention,"cache_channels":channels,"cache_conversation_kinds":kinds}}),
    )
}

fn project_context_policy(raw: &Preferences) -> Result<Value, ContextPreferenceError> {
    let ProjectedContextWindowLimits {
        count,
        tokens,
        max_count,
        max_tokens,
    } = project_context_window_limits(raw)?;
    let settings = project_summary_settings(raw)?;
    let summary = &settings["context"];
    Ok(json!({
            "message_count": count,
            "max_message_count": max_count,
            "token_budget": tokens,
            "max_token_budget": max_tokens,
            "summary_token_budget": summary["summary_token_budget"],
            "summary_retention_days": summary["summary_retention_days"],
            "cache_channels": summary["cache_channels"],
            "cache_conversation_kinds": summary["cache_conversation_kinds"],
    }))
}

fn project_context(raw:&Preferences,models:&PublicContextModelLabels)->Result<Value,ContextPreferenceError>{
    let mut policy=project_context_policy(raw)?;
    policy["models"]=json!({"text":models.text(),"image":models.image()});
    Ok(json!({"context":policy}))
}

/// Actual legacy claim context_policy excludes runtime model labels and is
/// selected from the same admitted writer transaction as the event and lease.
pub(crate) fn read_owner_context_policy(db:&rusqlite::Connection,owner:&AdmittedOwner<'_>)->Result<Value,ContextPreferenceError>{
    project_context_policy(&read_context_rows_from_connection(db,owner)?)
}

impl ReadStore {
    /// Read only the eight fixed preference keys from the admitted owner.
    /// No arbitrary key or model credentials are accepted or projected.
    /// One local SQLite snapshot, no configuration discovery at query time.
    pub(crate) fn owner_context_preferences(
        &self,
        owner: &AdmittedOwner<'_>,
        models: &PublicContextModelLabels,
    ) -> Result<Value, ContextPreferenceError> {
        project_context(&self.read_context_rows(owner)?, models)
    }

    /// The same single owner-scoped snapshot supplies both exact values and
    /// order. No second query or reconstructed order from a Value map.
    pub(crate) fn owner_context_wire_body(
        &self,
        owner: &AdmittedOwner<'_>,
        models: &PublicContextModelLabels,
    ) -> Result<Vec<u8>, ContextPreferenceError> {
        let raw = self.read_context_rows(owner)?;
        let body = project_context(&raw, models)?;
        ordered_context_wire(&raw, &body)
    }

    fn read_context_rows(
        &self,
        owner: &AdmittedOwner<'_>,
    ) -> Result<Preferences, ContextPreferenceError> {
        read_context_rows_from_connection(&self.connection,owner)
    }
}

fn read_context_rows_from_connection(db:&rusqlite::Connection,owner:&AdmittedOwner<'_>)->Result<Preferences,ContextPreferenceError>{
        let mut stmt = db.prepare(
            "SELECT key,value FROM user_preferences WHERE user_id=?1 AND key IN (
                'context_message_count','context_token_budget','context_max_message_count',
                'context_max_token_budget','summary_token_budget','summary_retention_days',
                'summary_cache_channels','summary_cache_conversation_kinds'
            )",
        )?;
        let rows = stmt.query_map(params![owner.user_id()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut raw = Preferences::new();
        for row in rows {
            let (key, value) = row?;
            raw.insert(key, value);
        }
        Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context_model_labels::TrustedPublicModelLabelSnapshot;
    use rusqlite::Connection;

    #[test]
    fn exact_existing_context_preferences_for_supported_owner_rows() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/owner_context_preference.json"
        ))
        .unwrap();
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!(
            "../tests/fixtures/owner_context_preference.sql"
        ))
        .unwrap();
        let store = ReadStore { connection: db };
        for case in fixture.as_array().unwrap() {
            let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
            let labels = PublicContextModelLabels::from_startup_snapshot(
                TrustedPublicModelLabelSnapshot::Known {
                    text: case["text_model"].as_str(),
                    image: case["image_model"].as_str(),
                },
            )
            .unwrap();
            let result = store.owner_context_preferences(&owner, &labels);
            if case["native_refused"] == true {
                assert!(matches!(
                    result,
                    Err(ContextPreferenceError::UnverifiedFlagObject)
                ));
            } else {
                assert_eq!(result.unwrap(), case["python_body"], "{}", case["owner"]);
            }
        }
    }

    #[test]
    fn missing_schema_is_not_the_owner_default() {
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let labels = PublicContextModelLabels::from_startup_snapshot(
            TrustedPublicModelLabelSnapshot::Known {
                text: None,
                image: None,
            },
        )
        .unwrap();
        assert!(matches!(
            store.owner_context_preferences(&owner, &labels),
            Err(ContextPreferenceError::Storage(_))
        ));
    }
}

#[path="context_preference_mutation.rs"]
pub(crate) mod mutation;
