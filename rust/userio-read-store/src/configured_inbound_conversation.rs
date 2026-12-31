//! Actual selected connected-provider conversation resolution and first
//! contact. Fixed worker fallback routes and current stored identity/reply
//! rules only; no new account/route/send grant. Exact scope/readback.
use super::{InboundMessageRow, InboundWriteError, SelectedIngressAccount};
use rusqlite::{params, Connection, OptionalExtension};
use userio_core::peer_identity::{conversation_key, PeerLexemes};

#[derive(PartialEq)]
struct ExistingConversation {
    id: String,
    source: String,
    account: String,
    peer: String,
    kind: String,
    key: String,
}
fn canonical_key(
    account: SelectedIngressAccount<'_>,
    peer: &str,
) -> Result<String, InboundWriteError> {
    use InboundWriteError::Scope;
    let folded = peer.to_ascii_lowercase();
    let (native_peer, sender, sender_folded) = match account {
        SelectedIngressAccount::Max { peer_id, .. } => {
            if peer != peer_id || !super::canonical_peer(peer) {
                return Err(Scope);
            }
            (peer, "", "")
        }
        SelectedIngressAccount::Matrix { .. } => {
            if !super::canonical_matrix_room(peer) {
                return Err(Scope);
            }
            (peer, "", "")
        }
        SelectedIngressAccount::Yandex{peer_id,..}=>{
            if peer!=peer_id || !super::yandex_identity(peer){return Err(Scope);}
            (peer,"","")
        }
        SelectedIngressAccount::Vk{peer_id,..}=>{
            if peer!=peer_id || !super::vk_peer(peer){return Err(Scope);}
            (peer,"","")
        }
        SelectedIngressAccount::Sms => {
            if peer.is_empty() || peer.chars().any(char::is_control) {return Err(Scope);}
            ("",peer,folded.as_str())
        }
        SelectedIngressAccount::Gmail { .. } => {
            if !peer.is_ascii()
                || userio_core::native_himalaya_sender::canonical_sender_address(peer)
                    .ok()
                    .flatten()
                    .as_deref()
                    != Some(peer)
            {
                return Err(Scope);
            }
            ("", peer, folded.as_str())
        }
    };
    Ok(conversation_key(PeerLexemes {
        source: account.source(),
        account_ref: account.account_ref(),
        peer_id: native_peer,
        sender,
        sender_folded,
        telegram_numeric_peer: false,
        native_sms: matches!(account,SelectedIngressAccount::Sms),
    }))
}
fn read_exact(
    db: &Connection,
    owner: &str,
    selector: &str,
    by_id: bool,
) -> Result<Option<ExistingConversation>, InboundWriteError> {
    let sql = if by_id {
        "SELECT id,source,account_ref,peer_id,conversation_kind,conversation_key FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2"
    } else {
        "SELECT id,source,account_ref,peer_id,conversation_kind,conversation_key FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND conversation_key=?2 COLLATE BINARY LIMIT 2"
    };
    let mut statement = db.prepare(sql)?;
    let mut rows = statement.query(params![owner, selector])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let actual = ExistingConversation {
        id: row.get(0)?,
        source: row.get(1)?,
        account: row.get(2)?,
        peer: row.get(3)?,
        kind: row.get(4)?,
        key: row.get(5)?,
    };
    if rows.next()?.is_some() {
        return Err(InboundWriteError::Conflict);
    }
    Ok(Some(actual))
}
fn require_scope(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    peer: &str,
    actual: &ExistingConversation,
) -> Result<(), InboundWriteError> {
    use InboundWriteError::Scope;
    let peer_matches = match account {
        SelectedIngressAccount::Max { .. } | SelectedIngressAccount::Matrix { .. } | SelectedIngressAccount::Vk{..} | SelectedIngressAccount::Yandex{..} => {
            actual.peer == peer
        }
        SelectedIngressAccount::Sms => actual.peer.is_empty() || actual.peer==peer,
        SelectedIngressAccount::Gmail { .. } => {
            actual.peer.is_empty()
                || actual.peer == peer
                || actual.peer == peer.to_ascii_lowercase()
        }
    };
    if actual.id.is_empty()
        || actual.source != account.source()
        || actual.account != account.account_ref()
        || !peer_matches
        || !matches!(
            actual.kind.as_str(),
            "direct" | "group" | "channel" | "unknown"
        )
        || matches!(account, SelectedIngressAccount::Gmail { .. } | SelectedIngressAccount::Sms)
            && !matches!(actual.kind.as_str(), "direct" | "unknown")
    {
        return Err(Scope);
    }
    let alias:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.phone_conversation_aliases WHERE user_id=?1 AND old_id=?2)",params![owner,actual.id],|r|r.get(0))?;
    if alias {
        return Err(Scope);
    }
    Ok(())
}
fn resolve(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    peer: &str,
) -> Result<Option<ExistingConversation>, InboundWriteError> {
    use InboundWriteError::{Conflict, Scope};
    let key = canonical_key(account, peer)?;
    if let Some(actual) = read_exact(db, owner, &key, false)? {
        require_scope(db, owner, account, peer, &actual)?;
        return Ok(Some(actual));
    }
    if matches!(account, SelectedIngressAccount::Gmail { .. }) {
        // Legacy contact-address fallback may point outside this mailbox.
        // Reuse only an exact already-persisted same-owner/account/source
        // alias, and never remap a foreign account or create a duplicate.
        let folded = peer.to_ascii_lowercase();
        let alias:Option<String>=db.query_row("SELECT conversation_id FROM main.contact_address_aliases WHERE user_id=?1 COLLATE BINARY AND address=?2 COLLATE BINARY",params![owner,folded],|r|r.get(0)).optional()?;
        if let Some(id) = alias {
            let actual = read_exact(db, owner, &id, true)?.ok_or(Conflict)?;
            require_scope(db, owner, account, peer, &actual)?;
            return Ok(Some(actual));
        }
    }
    // A surviving alternate-key row with the exact native/explicit peer is
    // ambiguous history, not permission to create another conversation.
    let alternate:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND account_ref=?3 COLLATE BINARY AND (peer_id=?4 COLLATE BINARY OR peer_id=?5 COLLATE BINARY))",params![owner,account.source(),account.account_ref(),peer,if matches!(account,SelectedIngressAccount::Gmail{..}){peer.to_ascii_lowercase()}else{peer.to_owned()}],|r|r.get(0))?;
    if alternate {
        return Err(Conflict);
    }
    if owner.is_empty() {
        return Err(Scope);
    }
    Ok(None)
}
pub(super) fn conversation(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    peer: &str,
) -> Result<String, InboundWriteError> {
    let existing = resolve(db, owner, account, peer)?.ok_or(InboundWriteError::Unsupported)?;
    if existing.kind == "unknown" && !matches!(account, SelectedIngressAccount::Matrix { .. }) {
        return Err(InboundWriteError::Unsupported);
    }
    Ok(existing.id)
}

#[derive(PartialEq)]
struct Policy {
    route: String,
    identity: Option<String>,
    mode: String,
}
fn policy_for(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    sender: &str,
) -> Result<Policy, InboundWriteError> {
    use InboundWriteError::Scope;
    let source = account.source();
    let identity:Option<String>=db.query_row("SELECT identity_id FROM main.identities WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND external_id=?3 COLLATE BINARY",params![owner,source,sender],|r|r.get(0)).optional()?;
    if identity.as_ref().is_some_and(|id| id.is_empty()) {
        return Err(Scope);
    }
    let rule: Option<(String, String)> = if let Some(id) = &identity {
        db.query_row("SELECT route_id,response_mode FROM main.reply_rules WHERE user_id=?1 COLLATE BINARY AND identity_id=?2 COLLATE BINARY AND source=?3 COLLATE BINARY",params![owner,id,source],|r|Ok((r.get(0)?,r.get(1)?))).optional()?
    } else {
        None
    };
    // Exact fixed connected workers, not an ambient fallback route:
    // max_accounts.py personal poll and account_connections.py poll_imap.
    let (route, mode) = rule.unwrap_or_else(|| {
        (
            match account {
                SelectedIngressAccount::Max { .. } => "max",
                SelectedIngressAccount::Gmail { .. } => "email-read-only",
                SelectedIngressAccount::Matrix { .. } => "matrix-read-only",
                SelectedIngressAccount::Sms => "sms",
                SelectedIngressAccount::Vk{..}=>"vk-personal-read-only",
                SelectedIngressAccount::Yandex{..}=>"manual",
            }
            .to_owned(),
            "approve".to_owned(),
        )
    });
    if route.is_empty() || !matches!(mode.as_str(), "suggest" | "approve" | "auto_send") {
        return Err(Scope);
    }
    Ok(Policy {
        route,
        identity,
        mode,
    })
}
fn deterministic_id(owner: &str, key: &str) -> String {
    crate::create_conversation_key_candidate::deterministic_local_id(owner,key)
}
fn presentation_policy(
    db: &Connection,
    owner: &str,
    cid: &str,
) -> Result<(String, Option<String>, String, f64, String), InboundWriteError> {
    Ok(db.query_row("SELECT route_id,identity_id,response_mode,updated_at,sender FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",params![owner,cid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?)
}
/// Actual legacy _message_kind promotion, only the previously unknown row.
/// No reply-policy change, account aliasing or historical event rewrite.
fn promote_unknown_kind(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    peer: &str,
    mut existing: ExistingConversation,
    kind: &str,
) -> Result<String, InboundWriteError> {
    use InboundWriteError::{Conflict, Readback};
    let prior = presentation_policy(db, owner, &existing.id)?;
    if existing.kind != "unknown"
        || db.execute(
            include_str!("inbound_conversation_kind_promote.sql"),
            params![
                kind,
                owner,
                existing.id,
                existing.source,
                existing.account,
                existing.peer
            ],
        )? != 1
    {
        return Err(Conflict);
    }
    existing.kind = kind.to_owned();
    if resolve(db, owner, account, peer)?.as_ref() != Some(&existing)
        || presentation_policy(db, owner, &existing.id)? != prior
    {
        return Err(Readback);
    }
    Ok(existing.id)
}

/// Exact selected worker first-contact storage branch. Existing conversation
/// policy stays unchanged; only current stored reply rule chooses a new row.
pub(super) fn ensure_first_contact(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    row: &InboundMessageRow<'_>,
    kind: &str,
    now: f64,
) -> Result<String, InboundWriteError> {
    use InboundWriteError::{Conflict, Readback, Scope};
    if !now.is_finite()
        || row.sender.is_empty()
        || !account.valid_key(row.peer_id, row.message_id)
        || !matches!(row.direction, "incoming" | "outgoing")
        || if matches!(account, SelectedIngressAccount::Matrix { .. }) {
            kind != "unknown"
        } else {
            !matches!(kind, "direct" | "group")
        }
        || matches!(account, SelectedIngressAccount::Gmail { .. } | SelectedIngressAccount::Sms)
            && (kind != "direct" || row.sender != row.peer_id)
    {
        return Err(Scope);
    }
    if let Some(existing) = resolve(db, owner, account, row.peer_id)? {
        // Connected Matrix has no actual room kind beyond legacy unknown.
        // Preserve any existing user/provider-known kind and policy.
        if matches!(account, SelectedIngressAccount::Matrix { .. }) {
            return Ok(existing.id);
        }
        if existing.kind == "unknown" {
            return promote_unknown_kind(db, owner, account, row.peer_id, existing, kind);
        }
        if existing.kind != kind {
            return Err(Scope);
        }
        return Ok(existing.id);
    }
    // First incoming (or historical outgoing) from the selected provider.
    // The exact current owner route_allowed branch is true for the default
    // owner; this persists policy only, never dispatches that route.
    let key = canonical_key(account, row.peer_id)?;
    let cid = deterministic_id(owner, &key);
    if read_exact(db, owner, &cid, true)?.is_some() {
        return Err(Conflict);
    }
    let occupied:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.messages WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND message_id=?3 COLLATE BINARY)",params![owner,account.source(),row.message_id],|r|r.get(0))?;
    if occupied {
        return Err(Conflict);
    }
    let policy = policy_for(db, owner, account, row.sender)?;
    let stored_peer = match account {
        SelectedIngressAccount::Max { .. } | SelectedIngressAccount::Matrix { .. } | SelectedIngressAccount::Vk{..} | SelectedIngressAccount::Yandex{..} => row.peer_id,
        SelectedIngressAccount::Gmail { .. } | SelectedIngressAccount::Sms => "",
    };
    if db.execute(
        include_str!("inbound_conversation_insert.sql"),
        params![
            owner,
            cid,
            key,
            policy.route,
            account.source(),
            row.sender,
            policy.identity,
            policy.mode,
            now,
            kind,
            stored_peer,
            account.account_ref()
        ],
    )? != 1
    {
        return Err(Conflict);
    }
    let actual = resolve(db, owner, account, row.peer_id)?.ok_or(Readback)?;
    if actual.id != cid || actual.key != key || actual.kind != kind || actual.peer != stored_peer {
        return Err(Readback);
    }
    let stored:(String,Option<String>,String,f64,String)=db.query_row("SELECT route_id,identity_id,response_mode,updated_at,sender FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",params![owner,cid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
    if stored.0 != policy.route
        || stored.1 != policy.identity
        || stored.2 != policy.mode
        || stored.3 != now
        || stored.4 != row.sender
        || policy_for(db, owner, account, row.sender)? != policy
    {
        return Err(Readback);
    }
    Ok(cid)
}
