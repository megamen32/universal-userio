//! Exact per-provider legacy preference key/CAS. Only the complete selected
//! text-page stage may invoke this, inside its retained savepoint.
use super::{CompleteTextIngressRow, InboundWriteError, SelectedIngressAccount};
use rusqlite::{params, Connection};

#[derive(Clone, Copy)]
pub(in crate::configured_owner_principal) enum SelectedPageCursor<'a> {
    Max {
        prior: Option<&'a str>,
        candidate: Option<i64>,
    },
    Gmail {
        prior: Option<&'a str>,
        candidate: Option<&'a str>,
    },
    /// Exact selected initial empty mailbox observation, never a normal
    /// message-page UID candidate. Only the sealed provider chooses this.
    Matrix {
        prior: Option<&'a str>,
        candidate: Option<&'a str>,
    },
    GmailEmptyInitial {
        prior: Option<&'a str>,
        candidate: &'a str,
    },
    Sms {
        prior:Option<&'a str>,
        page:&'a userio_core::sms_native_history::HistoryPage,
    },
    Vk{prior:Option<&'a str>,candidate:u64},
    YandexCatalog{prior:Option<&'a str>,timestamps:&'a [u64]},
}
#[derive(Clone, PartialEq)]
struct CursorState {
    value: String,
    updated_at: f64,
}
pub(super) struct PreparedCursor {
    key: String,
    before: Option<CursorState>,
    candidate: Option<String>,
}
pub(super) struct CursorReadback {
    pub(super) key: String,
    pub(super) value: Option<String>,
    pub(super) changed: bool,
    updated_at: Option<f64>,
}
fn read_cursor(
    db: &Connection,
    owner: &str,
    key: &str,
) -> Result<Option<CursorState>, InboundWriteError> {
    let mut statement=db.prepare("SELECT value,updated_at FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key=?2 COLLATE BINARY LIMIT 2")?;
    let mut rows = statement.query(params![owner, key])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let state = CursorState {
        value: row.get(0)?,
        updated_at: row.get(1)?,
    };
    if !state.updated_at.is_finite() || rows.next()?.is_some() {
        return Err(InboundWriteError::Conflict);
    }
    Ok(Some(state))
}
fn uid(raw: &str) -> Option<u32> {
    let n = raw.parse::<u32>().ok()?;
    (n > 0 && n.to_string() == raw).then_some(n)
}
fn gmail_value(raw: &str) -> Option<(u32, u32)> {
    let (v, n) = raw.split_once(':')?;
    Some((uid(v)?, uid(n)?))
}
// The actual retained IMAP observation accepts stored UID zero. Candidate
// message IDs themselves remain strictly positive/canonical.
fn gmail_position(raw: &str) -> Option<u32> {
    if raw.is_empty() {
        Some(0)
    } else if raw.bytes().all(|b| b.is_ascii_digit()) {
        raw.parse().ok()
    } else {
        None
    }
}
fn gmail_prior(prior: Option<&str>, validity: u32) -> Result<(bool, u32), InboundWriteError> {
    use InboundWriteError::Scope;
    let Some(raw) = prior else {
        return Ok((true, 0));
    };
    let (stored_epoch, stored_uid) = raw.split_once(':').unwrap_or(("", raw));
    let epoch = if stored_epoch.is_empty() {
        None
    } else {
        Some(
            gmail_position(stored_epoch)
                .filter(|v| *v > 0)
                .ok_or(Scope)?,
        )
    };
    let changed = epoch.is_some_and(|v| v != validity);
    // Legacy/new selected IMAP observation ignores the old UID when the
    // server proves a new UIDVALIDITY epoch; no invented prior position.
    let position = if changed {
        0
    } else {
        gmail_position(stored_uid).ok_or(Scope)?
    };
    Ok((changed, position))
}
pub(super) fn prepare_cursor(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    cursor: SelectedPageCursor<'_>,
    rows: &[CompleteTextIngressRow<'_>],
) -> Result<PreparedCursor, InboundWriteError> {
    use InboundWriteError::{Conflict, Scope};
    let (key, prior, candidate) = match (account, cursor) {
        (
            SelectedIngressAccount::Max {
                account_ref,
                peer_id,
                ..
            },
            SelectedPageCursor::Max { prior, candidate },
        ) => {
            let previous = match prior {
                None | Some("") => 0,
                Some(value) => value.trim().parse::<i64>().map_err(|_| Scope)?,
            };
            if candidate.is_some_and(|v| v <= 0 || v < previous || rows.is_empty()) {
                return Err(Scope);
            }
            (
                format!("max-personal:{account_ref}:{peer_id}"),
                prior,
                candidate.map(|v| v.to_string()),
            )
        }
        (
            SelectedIngressAccount::Gmail { account_ref, .. },
            SelectedPageCursor::Gmail { prior, candidate },
        ) => {
            if let Some(value) = candidate {
                let (validity, last_uid) = gmail_value(value).ok_or(Scope)?;
                let (initial, position) = gmail_prior(prior, validity)?;
                if last_uid < position || rows.iter().any(|r| r.message.reconciliation != initial) {
                    return Err(Scope);
                }
                let prefix = format!("{account_ref}:");
                let mut max = None;
                for row in rows {
                    let (v, n) =
                        gmail_value(row.message.message_id.strip_prefix(&prefix).ok_or(Scope)?)
                            .ok_or(Scope)?;
                    if v != validity {
                        return Err(Scope);
                    }
                    max = Some(max.map_or(n, |m: u32| m.max(n)));
                }
                if max != Some(last_uid) {
                    return Err(Scope);
                }
            }
            (
                format!("source_cursor:{account_ref}"),
                prior,
                candidate.map(str::to_owned),
            )
        }
        (
            SelectedIngressAccount::Gmail { account_ref, .. },
            SelectedPageCursor::GmailEmptyInitial { prior, candidate },
        ) => {
            let (epoch, raw_uid) = candidate.split_once(':').ok_or(Scope)?;
            let validity = uid(epoch).ok_or(Scope)?;
            let last_uid = gmail_position(raw_uid).ok_or(Scope)?;
            let (initial, _) = gmail_prior(prior, validity)?;
            if !rows.is_empty() || !initial || last_uid != 0 || raw_uid != "0" {
                return Err(Scope);
            }
            (
                format!("source_cursor:{account_ref}"),
                prior,
                Some(candidate.to_owned()),
            )
        }
        (
            SelectedIngressAccount::Matrix { account_ref, .. },
            SelectedPageCursor::Matrix { prior, candidate },
        ) => {
            // Matrix sync tokens are opaque. Preserve exact provider
            // next_batch, including punctuation, never parse or synthesize.
            if prior.is_some_and(|v| v.len() > 64 * 1024)
                || candidate.is_some_and(|v| v.is_empty() || v.len() > 64 * 1024)
            {
                return Err(Scope);
            }
            (
                format!("source_cursor:{account_ref}"),
                prior,
                candidate.map(str::to_owned),
            )
        }
        (SelectedIngressAccount::Sms,SelectedPageCursor::Sms{prior,page})=>{
            let selected=page.ordinary_selection(prior).map_err(|_|Scope)?;
            if selected.rows.len()!=rows.len() || selected.rows.iter().zip(rows).any(|(actual,row)| {
                let v=&row.message;
                actual.message_id!=v.message_id || actual.sender!=v.sender || actual.sender!=v.peer_id ||
                actual.body!=v.body || actual.received_at!=v.received_at || actual.provider_read!=v.provider_read ||
                actual.reconciliation!=v.reconciliation || v.direction!=actual.direction || row.conversation_kind!="direct" ||
                v.attachments_present || !row.attachments.is_empty() || !row.sender_name.is_empty() || !row.conversation_title.is_empty()
            }) {return Err(Scope);}
            ("source_cursor:sms-native-history:sms".into(),prior,Some(selected.cursor))
        }
        (SelectedIngressAccount::Vk{account_ref,peer_id,..},SelectedPageCursor::Vk{prior,candidate})=>{
            let previous=prior.filter(|v|!v.is_empty()).unwrap_or("0");
            let previous=previous.parse::<u64>().ok().filter(|v|v.to_string()==previous).ok_or(Scope)?;
            let prefix=format!("{account_ref}|{peer_id}:");
            let mut ids=Vec::new();
            for row in rows {
                if row.message.peer_id!=peer_id {
                    return Err(Scope);
                }
                let id=row.message.message_id.strip_prefix(&prefix).and_then(|v|v.parse::<u64>().ok().filter(|n|n.to_string()==v && *n>previous)).ok_or(Scope)?;
                ids.push(id);
            }
            if candidate<=previous || ids.last().copied()!=Some(candidate) || !ids.windows(2).all(|pair|pair[0]<pair[1]){return Err(Scope);}
            (format!("vk-personal:message-cursor:{account_ref}:{peer_id}"),prior,Some(candidate.to_string()))
        }
        (SelectedIngressAccount::Yandex{account_ref,peer_id,..},SelectedPageCursor::YandexCatalog{prior,timestamps})=>{
            // Actual sealed raw catalog timestamps include non-message control
            // frames; only canonical supported rows may appear in this page.
            let mut observed=std::collections::BTreeSet::new();
            if timestamps.iter().any(|v|*v==0||*v>9_007_199_254_740_991||!observed.insert(*v)){return Err(Scope);}
            let prefix=format!("{account_ref}|{peer_id}:");
            let mut ids=std::collections::BTreeSet::new();
            for row in rows{
                let msg=&row.message;
                let id=msg.message_id.strip_prefix(&prefix).and_then(|v|v.parse::<u64>().ok().filter(|n|n.to_string()==v)).ok_or(Scope)?;
                if msg.peer_id!=peer_id||!observed.contains(&id)||!ids.insert(id)||msg.attachments_present||!row.attachments.is_empty()
                    ||msg.received_at!=id as f64/1_000_000.0{return Err(Scope);}
            }
            if prior.filter(|v|!v.is_empty()).is_some_and(|v|v!="done"&&!v.parse::<u64>().is_ok_and(|n|n>0&&n.to_string()==v)){
                return Err(Scope);
            }
            let candidate=if prior.is_none_or(str::is_empty){Some(observed.first().map(u64::to_string).unwrap_or_else(||"done".into()))}else{None};
            (format!("yandex:backfill:{account_ref}:{peer_id}"),prior,candidate)
        }
        _ => return Err(Scope),
    };
    let before = read_cursor(db, owner, &key)?;
    if before.as_ref().map(|r| r.value.as_str()) != prior {
        return Err(Conflict);
    }
    Ok(PreparedCursor {
        key,
        before,
        candidate,
    })
}
pub(super) fn apply_cursor(
    db: &Connection,
    owner: &str,
    prepared: PreparedCursor,
    now: f64,
) -> Result<CursorReadback, InboundWriteError> {
    use InboundWriteError::{Conflict, Readback};
    if !now.is_finite() || read_cursor(db, owner, &prepared.key)? != prepared.before {
        return Err(Conflict);
    }
    let existing = prepared.before.as_ref().map(|v| v.value.as_str());
    let changed = prepared
        .candidate
        .as_deref()
        .is_some_and(|v| Some(v) != existing);
    let expected = if changed {
        let value = prepared.candidate.ok_or(Conflict)?;
        let count=match prepared.before.as_ref(){
            Some(before)=>db.execute(include_str!("inbound_cursor_update.sql"),params![value,now,owner,prepared.key,before.value,before.updated_at])?,
            None=>db.execute("INSERT OR IGNORE INTO main.user_preferences(user_id,key,value,updated_at) VALUES (?1,?2,?3,?4)",params![owner,prepared.key,value,now])?,
        };
        if count != 1 {
            return Err(Conflict);
        }
        Some(CursorState {
            value,
            updated_at: now,
        })
    } else {
        prepared.before
    };
    if read_cursor(db, owner, &prepared.key)? != expected {
        return Err(Readback);
    }
    Ok(CursorReadback {
        key: prepared.key,
        updated_at: expected.as_ref().map(|v| v.updated_at),
        value: expected.map(|v| v.value),
        changed,
    })
}

/// Reobserve the exact value and timestamp in a committed read snapshot.
pub(super) fn verify_cursor_readback(
    db: &Connection,
    owner: &str,
    expected: &CursorReadback,
) -> Result<(), InboundWriteError> {
    let actual = read_cursor(db, owner, &expected.key)?;
    if actual.as_ref().map(|v| v.value.as_str()) != expected.value.as_deref()
        || actual.as_ref().map(|v| v.updated_at) != expected.updated_at
    {
        return Err(InboundWriteError::Readback);
    }
    Ok(())
}
