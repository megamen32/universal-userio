//! Actual retained modern Gmail source from the existing fixed protected
//! ConnectorSecrets and explicit legacy OpenSSL CA contract. No production
//! worker activation; private selected runner verifies actual committed ingress.
use super::super::{
    configured_connected_vault::{Error as CustodyError, ProtectedVault, ROOT},
    configured_explicit_ca_source::{select_openssl_policy, Policy, RetainedCaSource},
};
use super::{GmailConnectedError as Error, GmailRow, RetainedGmailImap};
use crate::{
    gmail_connected_mime::{project_observation, ParsedGmailObservation},
    gmail_imap_wire::{open_selected_gmail_tls, ImapError, SelectedGmailIdentity},
};
use serde::Deserialize;
use subtle::ConstantTimeEq;
impl From<CustodyError> for Error {
    fn from(error: CustodyError) -> Self {
        match error {
            CustodyError::MissingBinding => Self::MissingBinding,
            CustodyError::Incompatible => Self::Incompatible,
            CustodyError::Changed => Self::Changed,
        }
    }
}
#[derive(Deserialize)]
struct VaultRecord {
    provider: String,
    user_id: String,
    account_id: String,
    host: String,
    port: u16,
    username: String,
    password: String,
}
impl VaultRecord {
    fn identity<'a>(&'a self, row: &GmailRow) -> Result<SelectedGmailIdentity<'a>, Error> {
        SelectedGmailIdentity::from_selected_record(
            &row.user_id,
            &row.account_id,
            &self.user_id,
            &self.account_id,
            &row.display_name,
            &self.provider,
            &self.host,
            self.port,
            &self.username,
            &self.password,
        )
        .map_err(|_| Error::Incompatible)
    }
    fn same(&self, other: &Self) -> bool {
        self.provider == other.provider
            && self.user_id == other.user_id
            && self.account_id == other.account_id
            && self.host == other.host
            && self.port == other.port
            && self.username == other.username
            && bool::from(self.password.as_bytes().ct_eq(other.password.as_bytes()))
    }
}
fn decode_record(bytes: &[u8], row: &GmailRow) -> Result<VaultRecord, Error> {
    let record: VaultRecord = serde_json::from_slice(bytes).map_err(|_| Error::Incompatible)?;
    record.identity(row)?;
    Ok(record)
}
fn read_record(vault: &ProtectedVault, row: &GmailRow) -> Result<VaultRecord, Error> {
    vault
        .read_record(|bytes| decode_record(bytes, row).map_err(|_| CustodyError::Incompatible))
        .map_err(Into::into)
}
fn process_vault_root() -> Result<(), Error> {
    if std::env::var_os("USERIO_CONNECTION_SECRETS_DIR").is_some_and(|s| s.to_str() != Some(ROOT)) {
        return Err(Error::MissingBinding);
    }
    Ok(())
}
struct PreparedGmailImap<'p, 'a, 'owner, 'store> {
    source: &'p RetainedGmailImap<'a, 'owner, 'store>,
    vault: ProtectedVault,
    record: VaultRecord,
    policy: Policy,
    ca: RetainedCaSource,
}
struct ObservedSelectedGmail<'s, 'p, 'a, 'owner, 'store> {
    prepared: &'s PreparedGmailImap<'p, 'a, 'owner, 'store>,
    prior_cursor: Option<String>,
    parsed: ParsedGmailObservation,
}
impl<'p, 'a, 'owner, 'store> PreparedGmailImap<'p, 'a, 'owner, 'store> {
    fn prepare(source: &'p RetainedGmailImap<'a, 'owner, 'store>) -> Result<Self, Error> {
        source.recheck()?;
        process_vault_root()?;
        let policy = select_openssl_policy(|k| std::env::var_os(k))?;
        let ca = RetainedCaSource::select(&policy)?;
        let vault = ProtectedVault::select(&source.row.reference)?;
        let record = read_record(&vault, &source.row)?;
        let prepared = Self {
            source,
            vault,
            record,
            policy,
            ca,
        };
        prepared.recheck()?;
        Ok(prepared)
    }
    fn recheck(&self) -> Result<(), Error> {
        self.source.recheck()?;
        process_vault_root()?;
        if select_openssl_policy(|k| std::env::var_os(k))? != self.policy
            || !self
                .record
                .same(&read_record(&self.vault, &self.source.row)?)
        {
            return Err(Error::Changed);
        }
        self.ca.recheck()?;
        self.source.recheck()
    }
    /// Real fixed provider read via the exact selected source. Private and
    /// currently uncalled until an admitted worker and durable ingress CAS
    /// exists. No cursor update, mark-read, dispatch or arbitrary account.
    fn observe<'s>(&'s self) -> Result<ObservedSelectedGmail<'s, 'p, 'a, 'owner, 'store>, Error> {
        self.recheck()?;
        let prior = self.source.read_cursor()?;
        let identity = self.record.identity(&self.source.row)?;
        let ca = self.ca.read_ca()?;
        let mut verify = || self.recheck().map_err(|_| ImapError::Changed);
        let mut session = open_selected_gmail_tls(&identity, &ca, &mut verify)
            .map_err(|_| Error::MissingBinding)?;
        let raw = session
            .observe_checked(prior.as_deref(), &mut verify)
            .map_err(|_| Error::MissingBinding)?;
        session
            .logout_checked(&mut verify)
            .map_err(|_| Error::MissingBinding)?;
        self.recheck()?;
        if self.source.read_cursor()? != prior {
            return Err(Error::Changed);
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::Changed)?
            .as_secs_f64();
        let parsed = project_observation(&self.source.row.account_id, raw, now)
            .map_err(|_| Error::Incompatible)?;
        self.recheck()?;
        if self.source.read_cursor()? != prior {
            return Err(Error::Changed);
        }
        Ok(ObservedSelectedGmail {
            prepared: self,
            prior_cursor: prior,
            parsed,
        })
    }
}

use super::super::configured_inbound_write::{
    page::{
        stage_complete_text_page, CompleteTextIngressRow, DurableTextPageReceipt,
        SelectedPageCursor, StagedCompleteTextPage,
    },
    stage_message_ingress_checked, InboundMessageRow, InboundWriteError, SelectedIngressAccount,
    StagedMessageRows,
};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use userio_core::native_himalaya_sender::canonical_sender_address;

fn checked_uid(text: &str, allow_zero: bool) -> Result<u32, InboundWriteError> {
    text.parse::<u32>()
        .ok()
        .filter(|n| (allow_zero || *n > 0) && n.to_string() == text)
        .ok_or(InboundWriteError::Scope)
}
fn selected_rows<'a>(
    account: &str,
    prior: Option<&str>,
    parsed: &'a ParsedGmailObservation,
) -> Result<Vec<InboundMessageRow<'a>>, InboundWriteError> {
    use InboundWriteError::{Scope, Unsupported};
    if parsed.uid_validity == 0 || parsed.messages.is_empty() {
        return Err(Unsupported);
    }
    let (prior_epoch, prior_uid) = prior
        .map(|value| value.split_once(':').unwrap_or(("", value)))
        .unwrap_or(("", ""));
    let reset = !prior_epoch.is_empty() && checked_uid(prior_epoch, false)? != parsed.uid_validity;
    if parsed.initial != (prior.is_none() || reset) {
        return Err(Scope);
    }
    let prior_uid = if parsed.initial || prior_uid.is_empty() {
        0
    } else {
        checked_uid(prior_uid, true)?
    };
    if parsed.messages.len() > if parsed.initial { 25 } else { 100 } {
        return Err(Unsupported);
    }
    let prefix = format!("{account}:{}:", parsed.uid_validity);
    let mut previous = prior_uid;
    let mut rows = Vec::with_capacity(parsed.messages.len());
    for row in &parsed.messages {
        let uid = checked_uid(row.message_id.strip_prefix(&prefix).ok_or(Scope)?, false)?;
        if uid <= previous
            || row.reconciliation != parsed.initial
            || row.body.is_empty()
            || !row.received_at.is_finite()
            || row.received_at <= 1.0
        {
            return Err(Scope);
        }
        // Peer is the legacy exact parsed sender; modern Gmail conversation
        // key is its ASCII-folded address, not a persisted native IMAP peer.
        if !row.sender.is_ascii()
            || canonical_sender_address(&row.sender)
                .ok()
                .flatten()
                .as_deref()
                != Some(row.sender.as_str())
        {
            return Err(Unsupported);
        }
        // Exact modern IMAP legacy InboxMessage publishes only normalized
        // subject/body. Its MIME decoder excludes explicitly attached
        // multipart parts, including the attachment-only fallback. Raw
        // evidence is retained in ParsedGmailMessage, but no attachment
        // descriptor or bytes are part of the actual published envelope.
        previous = uid;
        rows.push(InboundMessageRow {
            message_id: &row.message_id,
            peer_id: &row.sender,
            sender: &row.sender,
            body: &row.body,
            direction: "incoming",
            received_at: row.received_at,
            sender_is_bot: false,
            edited_at: None,
            provider_read: None,
            provider_reply_to: "",
            provider_thread_id: "",
            reconciliation: row.reconciliation,
            attachments_present: false,
        });
    }
    if parsed.candidate_cursor.as_deref()
        != Some(format!("{}:{previous}", parsed.uid_validity).as_str())
    {
        return Err(Scope);
    }
    Ok(rows)
}
impl RetainedGmailImap<'_, '_, '_> {
    fn verify_writer_selection(
        &self,
        db: &Connection,
        prior: Option<&str>,
        rows: &[InboundMessageRow<'_>],
        existing_only: bool,
    ) -> Result<(), InboundWriteError> {
        use InboundWriteError::{Scope, Unsupported};
        let mut stmt=db.prepare("SELECT display_name,provider,can_read,enabled,credential_ref FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2")?;
        let mut results = stmt.query(params![self.row.user_id, self.row.account_id])?;
        let row = results.next()?.ok_or(Scope)?;
        let current: (String, String, i64, i64, String) = (
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
        );
        if current.0 != self.row.display_name
            || current.1 != "email"
            || current.2 != 1
            || current.3 != 1
            || current.4 != self.row.reference
            || results.next()?.is_some()
        {
            return Err(Scope);
        }
        let key = format!("source_cursor:{}", self.row.account_id);
        let mut stmt=db.prepare("SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key=?2 COLLATE BINARY LIMIT 2")?;
        let mut results = stmt.query(params![self.row.user_id, key])?;
        let current = results.next()?.map(|r| r.get::<_, String>(0)).transpose()?;
        if current.as_deref() != prior || results.next()?.is_some() {
            return Err(Scope);
        }
        // Complete text stage owns the actual canonical first-contact
        // resolution and same-account alias check, with exact kind/route
        // readback. The row-only subset still requires an existing direct
        // canonical conversation.
        if !existing_only {
            return Ok(());
        }
        // Existing ordinary direct conversation only; no implicit new
        // contact/route/workspace effect or alias cross-account fallback.
        let mut keys = std::collections::BTreeSet::new();
        for row in rows {
            let key = format!(
                "{}:{}",
                self.row.account_id,
                row.sender.to_ascii_lowercase()
            );
            if !keys.insert(key.clone()) {
                continue;
            }
            let mut statement=db.prepare("SELECT conversation_kind FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND account_ref=?2 COLLATE BINARY AND conversation_key=?3 COLLATE BINARY LIMIT 2")?;
            let mut results =
                statement.query(params![self.row.user_id, self.row.account_id, key])?;
            let kind: String = results.next()?.ok_or(Unsupported)?.get(0)?;
            if kind != "direct" || results.next()?.is_some() {
                return Err(Scope);
            }
        }
        Ok(())
    }
    // Private caller only: actual provider observation must carry retained
    // selected source and exact prior cursor. Row stage is not page ACK.
    fn stage_parsed_rows(
        &self,
        tx: &mut Transaction<'_>,
        prior: Option<&str>,
        parsed: &ParsedGmailObservation,
        guard: &mut impl FnMut(&Connection) -> Result<(), InboundWriteError>,
    ) -> Result<StagedMessageRows, InboundWriteError> {
        let rows = selected_rows(&self.row.account_id, prior, parsed)?;
        self.recheck().map_err(|_| InboundWriteError::Scope)?;
        if self
            .read_cursor()
            .map_err(|_| InboundWriteError::Scope)?
            .as_deref()
            != prior
        {
            return Err(InboundWriteError::Scope);
        }
        self.verify_writer_selection(tx, prior, &rows, true)?;
        guard(tx)?;
        stage_message_ingress_checked(
            tx,
            self.store,
            self.owner,
            SelectedIngressAccount::Gmail {
                account_ref: &self.row.account_id,
                credential_ref: &self.row.reference,
            },
            &rows,
            |db| {
                self.recheck().map_err(|_| InboundWriteError::Scope)?;
                if self
                    .read_cursor()
                    .map_err(|_| InboundWriteError::Scope)?
                    .as_deref()
                    != prior
                {
                    return Err(InboundWriteError::Scope);
                }
                self.verify_writer_selection(db, prior, &rows, true)?;
                guard(db)
            },
        )
    }
    /// Actual selected canonical nonempty text page. All native MIME rows,
    /// exact prior/candidate UID boundary, current owner/account/cursor,
    /// first-contact route/identity and full text effects stage together.
    /// No external ACK or actual activated writer commit is performed.
    fn stage_complete_gmail_page(
        &self,
        tx: &mut Transaction<'_>,
        prior: Option<&str>,
        parsed: &ParsedGmailObservation,
        guard: &mut impl FnMut(&Connection) -> Result<(), InboundWriteError>,
    ) -> Result<StagedCompleteTextPage, InboundWriteError> {
        let (rows, cursor) = if parsed.messages.is_empty() {
            // Actual sealed IMAP observation may prove an initial empty
            // mailbox or a changed UIDVALIDITY with no messages. Only the
            // canonical positive UIDVALIDITY:0 candidate can advance.
            let expected = format!("{}:0", parsed.uid_validity);
            let candidate = parsed
                .candidate_cursor
                .as_deref()
                .ok_or(InboundWriteError::Unsupported)?;
            if !parsed.initial || parsed.uid_validity == 0 || candidate != expected {
                return Err(InboundWriteError::Unsupported);
            }
            (
                Vec::new(),
                SelectedPageCursor::GmailEmptyInitial { prior, candidate },
            )
        } else {
            (
                selected_rows(&self.row.account_id, prior, parsed)?,
                SelectedPageCursor::Gmail {
                    prior,
                    candidate: parsed.candidate_cursor.as_deref(),
                },
            )
        };
        self.recheck().map_err(|_| InboundWriteError::Scope)?;
        if self
            .read_cursor()
            .map_err(|_| InboundWriteError::Scope)?
            .as_deref()
            != prior
        {
            return Err(InboundWriteError::Scope);
        }
        self.verify_writer_selection(tx, prior, &rows, false)?;
        guard(tx)?;
        let rows = rows
            .into_iter()
            .map(|message| CompleteTextIngressRow {
                message,
                sender_name: "",
                conversation_title: "",
                conversation_kind: "direct",
                attachments: &[],
            })
            .collect::<Vec<_>>();
        stage_complete_text_page(
            tx,
            self.store,
            self.owner,
            SelectedIngressAccount::Gmail {
                account_ref: &self.row.account_id,
                credential_ref: &self.row.reference,
            },
            &rows,
            cursor,
            |db| {
                self.recheck().map_err(|_| InboundWriteError::Scope)?;
                if self
                    .read_cursor()
                    .map_err(|_| InboundWriteError::Scope)?
                    .as_deref()
                    != prior
                {
                    return Err(InboundWriteError::Scope);
                }
                // The complete page owns exact canonical conversation/alias/
                // kind/route and row readback. No duplicate provider key guess.
                let empty: &[InboundMessageRow<'_>] = &[];
                self.verify_writer_selection(db, prior, empty, false)?;
                guard(db)
            },
        )
    }
    fn verify_complete_gmail_page(
        &self,
        staged: StagedCompleteTextPage,
        db: &Connection,
        parsed: &ParsedGmailObservation,
        guard: &mut impl FnMut(&Connection) -> Result<(), InboundWriteError>,
    ) -> Result<DurableTextPageReceipt, InboundWriteError> {
        let expected = parsed
            .candidate_cursor
            .as_deref()
            .ok_or(InboundWriteError::Scope)?;
        let key = format!("source_cursor:{}", self.row.account_id);
        if staged.cursor_readback().0 != key || staged.cursor_readback().1 != Some(expected) {
            return Err(InboundWriteError::Readback);
        }
        staged.verify_committed(
            db,
            self.store,
            self.owner,
            SelectedIngressAccount::Gmail {
                account_ref: &self.row.account_id,
                credential_ref: &self.row.reference,
            },
            |reader| {
                self.recheck().map_err(|_| InboundWriteError::Scope)?;
                if self
                    .read_cursor()
                    .map_err(|_| InboundWriteError::Scope)?
                    .as_deref()
                    != Some(expected)
                {
                    return Err(InboundWriteError::Readback);
                }
                self.verify_writer_selection(reader, Some(expected), &[], false)?;
                guard(reader)
            },
        )
    }
}
struct StagedSelectedGmailComplete<'o, 's, 'p, 'a, 'owner, 'store> {
    observation: &'o ObservedSelectedGmail<'s, 'p, 'a, 'owner, 'store>,
    staged: StagedCompleteTextPage,
}
struct StagedSelectedGmailRows<'o, 's, 'p, 'a, 'owner, 'store> {
    observation: &'o ObservedSelectedGmail<'s, 'p, 'a, 'owner, 'store>,
    rows: StagedMessageRows,
}
impl<'s, 'p, 'a, 'owner, 'store> ObservedSelectedGmail<'s, 'p, 'a, 'owner, 'store> {
    /// Only actual selected provider observation calls the held-writer
    /// stage. The resulting evidence covers ordinary message rows only;
    /// durable complete ingress/workspace/cursor receipt remains absent.
    fn stage_message_rows<'o>(
        &'o self,
        tx: &mut Transaction<'_>,
    ) -> Result<StagedSelectedGmailRows<'o, 's, 'p, 'a, 'owner, 'store>, InboundWriteError> {
        let rows = self.prepared.source.stage_parsed_rows(
            tx,
            self.prior_cursor.as_deref(),
            &self.parsed,
            &mut |_| {
                self.prepared
                    .recheck()
                    .map_err(|_| InboundWriteError::Scope)
            },
        )?;
        Ok(StagedSelectedGmailRows {
            observation: self,
            rows,
        })
    }
    fn stage_complete_text<'o>(
        &'o self,
        tx: &mut Transaction<'_>,
    ) -> Result<StagedSelectedGmailComplete<'o, 's, 'p, 'a, 'owner, 'store>, InboundWriteError>
    {
        let staged = self.prepared.source.stage_complete_gmail_page(
            tx,
            self.prior_cursor.as_deref(),
            &self.parsed,
            &mut |_| {
                self.prepared
                    .recheck()
                    .map_err(|_| InboundWriteError::Scope)
            },
        )?;
        Ok(StagedSelectedGmailComplete {
            observation: self,
            staged,
        })
    }
}

impl StagedSelectedGmailComplete<'_, '_, '_, '_, '_, '_> {
    fn verify_committed(
        self,
        db: &Connection,
    ) -> Result<DurableTextPageReceipt, InboundWriteError> {
        let observation = self.observation;
        observation.prepared.source.verify_complete_gmail_page(
            self.staged,
            db,
            &observation.parsed,
            &mut |_| {
                observation
                    .prepared
                    .recheck()
                    .map_err(|_| InboundWriteError::Scope)
            },
        )
    }
}

use super::super::configured_connected_poll_source::{
    ConnectedSlotRunFailure, ConnectedSlotRunFailureReason as Failure, ConnectedSlotRunReceipt,
};
use super::{retain_selected_gmail, ReadStore, SelectedEmailSlot, VerifiedConfiguredOwner};

/// Selected actual modern Gmail read, ordinary complete ingress and
/// commit/readback on the retained activated writer. No provider mark-read.
pub(crate) fn run_selected_gmail_slot<'a, 'owner, 'store>(
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedEmailSlot<'a, 'owner, 'store>,
    writer: &mut Connection,
) -> Result<ConnectedSlotRunReceipt, ConnectedSlotRunFailure> {
    let mut verified = ConnectedSlotRunReceipt::default();
    let source = retain_selected_gmail(store, owner, slot).map_err(|e| {
        verified.failure(match e {
            Error::Changed => Failure::CustodyChanged,
            _ => Failure::SourceUnavailable,
        })
    })?;
    let prepared = PreparedGmailImap::prepare(&source).map_err(|e| {
        verified.failure(match e {
            Error::Changed => Failure::CustodyChanged,
            _ => Failure::SourceUnavailable,
        })
    })?;
    let observation = prepared.observe().map_err(|e| {
        verified.failure(match e {
            Error::Changed => Failure::CustodyChanged,
            _ => Failure::ObservationFailed,
        })
    })?;
    if observation.parsed.messages.is_empty()
        && !observation.parsed.initial
        && observation.parsed.candidate_cursor.is_none()
    {
        verified.empty_pages += 1;
        return Ok(verified);
    }
    // A sealed initial empty UIDVALIDITY:0 is a real preference effect,
    // not a no-op; it follows the exact same writer commit/readback path.
    let mut tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
    let staged = match observation.stage_complete_text(&mut tx) {
        Ok(staged) => staged,
        Err(error) => {
            tx.rollback()
                .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
            return Err(verified.failure(match error {
                InboundWriteError::Scope => Failure::CustodyChanged,
                InboundWriteError::Unsupported => Failure::UnsupportedObservation,
                _ => Failure::IngressUnavailable,
            }));
        }
    };
    tx.commit()
        .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
    let receipt = staged
        .verify_committed(writer)
        .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
    verified.record_durable(receipt);
    Ok(verified)
}

#[cfg(test)]
#[path = "configured_gmail_connected_vault_tests.rs"]
mod tests;
