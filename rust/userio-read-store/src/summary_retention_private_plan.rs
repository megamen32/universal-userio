//! Legacy stale-summary metadata plan only, not a maintenance effect.
//! Future caller must supply complete, coherent, already trusted same-owner
//! facts and the existing owner_context_preferences projection, from one
//! snapshot. Neither that producer nor a write/custody phase is created here.
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

#[derive(Debug)]
pub(crate) struct SummaryMetadata<'a> {
    pub owner: &'a str,
    pub conversation: &'a str,
    pub updated_at: f64,
}

#[derive(Debug)]
pub(crate) struct ConversationMetadata<'a> {
    pub owner: &'a str,
    pub id: &'a str,
    pub source: &'a str,
    pub kind: Option<&'a str>,
}

pub(crate) struct ProjectedOwnerSettings<'a> {
    pub owner: &'a str,
    pub context_projection: &'a Value,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct IncoherentFacts;

pub(crate) fn python_strip_lower(raw: &str) -> String {
    raw.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
        .to_lowercase()
}

pub(crate) fn cache_channel(source: &str) -> String {
    let value = python_strip_lower(source);
    if matches!(value.as_str(), "mail" | "email" | "gmail")
        || ["gmail:", "email:"]
            .iter()
            .any(|prefix| value.starts_with(*prefix))
    {
        "gmail".into()
    } else if value.starts_with("matrix:") {
        "matrix".into()
    } else if value.starts_with("chatgpt:") {
        "chatgpt".into()
    } else {
        value
    }
}

fn flags(value: &Value) -> Result<&Map<String, Value>, IncoherentFacts> {
    let object = value.as_object().ok_or(IncoherentFacts)?;
    if object.values().any(|v| !v.is_boolean()) {
        return Err(IncoherentFacts);
    }
    Ok(object)
}

fn cache_enabled(
    conversation: &ConversationMetadata<'_>,
    channels: &Map<String, Value>,
    kinds: &Map<String, Value>,
) -> bool {
    let channel = cache_channel(conversation.source);
    let kind = python_strip_lower(
        conversation
            .kind
            .filter(|k| !k.is_empty())
            .unwrap_or("unknown"),
    );
    channels.get(&channel) == Some(&Value::Bool(true))
        && kinds.get(&kind) == Some(&Value::Bool(true))
}

/// Preserve the input summary observation order (legacy SELECT has no
/// ORDER BY). The returned IDs are candidate hints, not authority to delete.
/// Do not merge alias IDs, infer owner/settings, read content or call models.
pub(crate) fn stale_candidates<'a>(
    owner: &str,
    settings: &ProjectedOwnerSettings<'_>,
    now: f64,
    summaries: &'a [SummaryMetadata<'a>],
    conversations: &[ConversationMetadata<'_>],
) -> Result<Vec<&'a str>, IncoherentFacts> {
    if owner.is_empty() || owner != settings.owner || !now.is_finite() {
        return Err(IncoherentFacts);
    }
    let context = settings
        .context_projection
        .get("context")
        .ok_or(IncoherentFacts)?;
    let retention = context
        .get("summary_retention_days")
        .and_then(Value::as_u64)
        .filter(|r| *r <= 3650)
        .ok_or(IncoherentFacts)?;
    let channels = flags(context.get("cache_channels").ok_or(IncoherentFacts)?)?;
    let kinds = flags(
        context
            .get("cache_conversation_kinds")
            .ok_or(IncoherentFacts)?,
    )?;
    let cutoff = if retention == 0 {
        None
    } else {
        Some(now - (retention as f64) * 86_400.0)
    };
    if cutoff.is_some_and(|c| !c.is_finite()) {
        return Err(IncoherentFacts);
    }

    let mut by_conversation = HashMap::new();
    for conversation in conversations {
        if conversation.owner != owner
            || conversation.id.is_empty()
            || by_conversation
                .insert(conversation.id, conversation)
                .is_some()
        {
            return Err(IncoherentFacts);
        }
    }
    let mut ids = HashSet::new();
    let mut stale = Vec::new();
    for summary in summaries {
        if summary.owner != owner
            || summary.conversation.is_empty()
            || !summary.updated_at.is_finite()
            || !ids.insert(summary.conversation)
        {
            return Err(IncoherentFacts);
        }
        let candidate = by_conversation
            .get(summary.conversation)
            .map_or(true, |conversation| {
                !cache_enabled(conversation, channels, kinds)
                    || cutoff.is_some_and(|c| summary.updated_at < c)
            });
        if candidate {
            stale.push(summary.conversation);
        }
    }
    Ok(stale)
}

#[cfg(test)]
#[path = "summary_retention_private_plan_tests.rs"]
mod tests;

// Separate composed trim/stale proposal; no maintenance executor.
#[path = "summary_maintenance_proposal_compose.rs"]
pub(crate) mod summary_maintenance_proposal_compose;
