//! Ordinary non-Telegram/non-SMS legacy body merge in the complete page only.
//! The provider-specific edit clock paths remain separate; no cursor here.
use super::{InboundMessageRow, InboundWriteError, MessageState};
use rusqlite::{params, Connection};

#[derive(Clone, Copy)]
pub(super) enum BodyPolicy {
    RequireUnchanged,
    LegacyOrdinary(f64),
}
#[derive(PartialEq)]
enum BodyChange<'a> {
    Unchanged,
    ReplacePlaceholder(&'a str),
    Edit(&'a str, f64),
}
fn strip(body: &str) -> &str {
    body.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}
fn plan<'a>(
    old: &str,
    incoming: &'a str,
    edited: Option<f64>,
    now: f64,
    preserve_incoming: bool,
) -> Result<BodyChange<'a>, InboundWriteError> {
    if !now.is_finite() || edited.is_some_and(|v| !v.is_finite()) {
        return Err(InboundWriteError::Scope);
    }
    let new_body = if preserve_incoming {
        incoming
    } else {
        strip(incoming)
    };
    let old_trim = strip(old);
    let old_placeholder =
        old_trim.is_empty() || (old_trim.starts_with('[') && old_trim.ends_with(']'));
    let new_is_text =
        !new_body.is_empty() && !(new_body.starts_with('[') && new_body.ends_with(']'));
    if old_placeholder && new_is_text {
        Ok(BodyChange::ReplacePlaceholder(new_body))
    } else if new_is_text && new_body != old {
        Ok(BodyChange::Edit(
            new_body,
            edited.filter(|v| *v != 0.0).unwrap_or(now),
        ))
    } else {
        Ok(BodyChange::Unchanged)
    }
}
pub(super) fn apply_body_change(
    db: &Connection,
    owner: &str,
    source: &str,
    row: &InboundMessageRow<'_>,
    state: &mut MessageState,
    policy: BodyPolicy,
) -> Result<bool, InboundWriteError> {
    use InboundWriteError::Conflict;
    let BodyPolicy::LegacyOrdinary(now) = policy else {
        return if state.body == row.body {
            Ok(false)
        } else {
            Err(Conflict)
        };
    };
    let effect = plan(
        &state.body,
        row.body,
        row.edited_at,
        now,
        source == "telegram",
    )?;
    match effect {
        BodyChange::Unchanged => Ok(false),
        BodyChange::ReplacePlaceholder(body) => {
            if db.execute(
                include_str!("inbound_body_placeholder.sql"),
                params![
                    body,
                    owner,
                    source,
                    row.message_id,
                    state.conversation,
                    state.body,
                    state.edited_at
                ],
            )? != 1
            {
                return Err(Conflict);
            }
            state.body = body.to_owned();
            Ok(true)
        }
        BodyChange::Edit(body, edited_at) => {
            if db.execute(
                include_str!("inbound_body_edit.sql"),
                params![
                    body,
                    edited_at,
                    owner,
                    source,
                    row.message_id,
                    state.conversation,
                    state.body,
                    state.edited_at
                ],
            )? != 1
            {
                return Err(Conflict);
            }
            state.body = body.to_owned();
            state.edited_at = Some(edited_at);
            Ok(true)
        }
    }
}
