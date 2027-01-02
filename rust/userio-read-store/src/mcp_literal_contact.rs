//! Actual owner-scoped literal contact resolution. No provider lookup,
//! credentials, write permission, chat creation or external traffic.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{json, Value};
use userio_core::contact_projection::{project_literal_contact, LiteralContactError};

fn failure(code: &str) -> Value {
    json!({"ok":false,"error":code,"code":code})
}
fn strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}

/// Gmail's legacy literal branch uses only the selected account's registered
/// Himalaya label and a local address parser. It does not open a mailbox.
/// Unsupported registry metadata and ambiguous input must not select a peer.
fn gmail_literal_contact(account: &str, alias: Option<&str>, identifier: &str) -> Result<Value, ()> {
    let alias = alias
        .filter(|value| userio_core::gmail_role_aliases::is_literal_named_himalaya_alias(value))
        .ok_or(())?;
    let invalid = || Ok(failure("contact_mail_address_required"));
    if identifier.chars().any(|ch| matches!(ch, '\r' | '\n')) {
        return invalid();
    }
    let Ok(addresses) = mailparse::addrparse(identifier) else {
        return invalid();
    };
    let [mailparse::MailAddr::Single(single)] = addresses.as_slice() else {
        return invalid();
    };
    let bare = strip(&single.addr);
    // Python mail_address uses full Unicode casefold without NFKC; the
    // existing pinned folding primitive has exactly that operation.
    let address = userio_core::search_raw_normalize::default_full_casefold(
        bare.chars(),
        bare.len(),
    );
    let Some((local, domain)) = address.split_once('@') else {
        return invalid();
    };
    if local.is_empty()
        || domain.contains('@')
        || address.chars().any(|ch| ch.is_whitespace() || matches!(ch, '\u{1c}'..='\u{1f}'))
        || !domain.char_indices().any(|(i, ch)| i > 0 && ch == '.' && i + 1 < domain.len())
    {
        return invalid();
    }
    let source = if alias == "gmail" { "gmail".to_owned() } else { format!("gmail:{alias}") };
    Ok(json!({"ok":true,"peer":{"provider":"gmail","account_ref":account,
        "channel":source,"peer_id":address,"display_name":address,
        "route_id":"gmail-read-only","peer_kind":"direct","identifier":identifier}}))
}

impl ReadStore {
    pub(crate) fn owner_primary_literal_contact_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        arguments: &Value,
        snapshot: &Transaction<'_>,
    ) -> Result<Value, ()> {
        if !std::ptr::eq(&self.connection, &**snapshot)
            || snapshot.is_autocommit()
            || !self.connection.is_readonly("main").map_err(|_| ())?
            || !snapshot
                .query_row("PRAGMA query_only", [], |r| r.get::<_, bool>(0))
                .map_err(|_| ())?
            || !self
                .inspect_core_read_schema()
                .map_err(|_| ())?
                .issues()
                .is_empty()
        {
            return Err(());
        }
        let account = arguments
            .get("account_ref")
            .and_then(Value::as_str)
            .map(strip)
            .filter(|s| !s.is_empty() && s.chars().count() <= 128)
            .ok_or(())?;
        let identifier = arguments
            .get("identifier")
            .and_then(Value::as_str)
            .map(strip)
            .filter(|s| !s.is_empty() && s.chars().count() <= 256)
            .ok_or(())?;
        // ContactStarter.account(...need_send=False) requires exact owner,
        // id and enabled state, not reply capability or credential_ref.
        // Observe only the documented nonsecret Gmail alias, never return
        // or interpret arbitrary credential references as addresses.
        let row: Option<(String, i64, Option<String>)> = snapshot.query_row(
            "SELECT provider,enabled,CASE WHEN provider='gmail' COLLATE BINARY
              AND typeof(credential_ref)='text'
              AND substr(credential_ref,1,9)='himalaya:' COLLATE BINARY
              THEN substr(credential_ref,10) ELSE NULL END
             FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",
            params![owner.user_id(),account], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).optional().map_err(|_|())?;
        let Some((provider, enabled, gmail_alias)) = row else {
            return Ok(failure("contact_account_not_found"));
        };
        if enabled == 0 {
            return Ok(failure("contact_account_disabled"));
        }
        if strip(&provider).eq_ignore_ascii_case("gmail") {
            return gmail_literal_contact(account, gmail_alias.as_deref(), identifier);
        }
        match project_literal_contact(&provider, account, identifier) {
            Ok(peer) => Ok(json!({"ok":true,"peer":peer})),
            Err(LiteralContactError::PhoneRequired) => Ok(failure("contact_phone_required")),
            Err(LiteralContactError::MatrixRoomRequired) => {
                Ok(failure("contact_matrix_room_id_required"))
            }
            Err(LiteralContactError::UnsupportedProvider) => Err(()),
        }
    }
}
