//! Same-open protected ConnectorSecrets source for exact retained MAX account.
//! No production TLS publisher, no network/ingress activation.
use super::super::configured_connected_vault::{Error as CustodyError, ProtectedVault, ROOT};
use super::{MaxPollError, MaxRow, RetainedMaxPoll};
use serde::Deserialize;
use std::ffi::OsString;
#[path = "configured_max_tls_source.rs"]
mod configured_max_tls_source;
use configured_max_tls_source::RetainedTlsPolicy;
use subtle::ConstantTimeEq;
use userio_max_adapter::max_session::{
    ConnectSocket, MaxSession, PersonalPoll, SelectedIdentity, SessionError,
};
use userio_max_adapter::max_web_socket::MaxWebConnector;

type Error = MaxPollError;
impl From<CustodyError> for MaxPollError {
    fn from(error: CustodyError) -> Self {
        match error {
            CustodyError::MissingBinding => Self::MissingBinding,
            CustodyError::Incompatible => Self::Incompatible,
            CustodyError::Changed => Self::Changed,
        }
    }
}
fn read_record(vault: &ProtectedVault, row: &MaxRow) -> Result<VaultRecord, Error> {
    vault
        .read_record(|bytes| decode_record(bytes, row).map_err(|_| CustodyError::Incompatible))
        .map_err(Into::into)
}
#[derive(Deserialize)]
struct VaultRecord {
    provider: String,
    kind: String,
    user_id: String,
    account_id: String,
    max_user_id: String,
    token: String,
    device_id: String,
}
impl VaultRecord {
    fn same(&self, other: &Self) -> bool {
        self.provider == other.provider
            && self.kind == other.kind
            && self.user_id == other.user_id
            && self.account_id == other.account_id
            && self.max_user_id == other.max_user_id
            && bool::from(self.token.as_bytes().ct_eq(other.token.as_bytes()))
            && bool::from(self.device_id.as_bytes().ct_eq(other.device_id.as_bytes()))
    }
    fn identity(&self) -> SelectedIdentity<'_> {
        SelectedIdentity {
            token: &self.token,
            device_id: &self.device_id,
            expected_user_id: &self.max_user_id,
            app_version: "26.12.10",
        }
    }
}
fn decode_record(bytes: &[u8], row: &MaxRow) -> Result<VaultRecord, Error> {
    let v: VaultRecord = serde_json::from_slice(bytes).map_err(|_| Error::Incompatible)?;
    let value_valid = |v: &str| {
        !v.is_empty()
            && v.len() <= 16_384
            && !v.chars().any(|c| c.is_control() || c.is_whitespace())
    };
    if v.provider != "max"
        || v.kind != "personal"
        || v.user_id != row.user_id
        || v.account_id != row.account_id
        || v.max_user_id != row.max_user_id
        || !value_valid(&v.token)
        || !value_valid(&v.device_id)
    {
        return Err(Error::Incompatible);
    }
    Ok(v)
}
#[derive(Eq, PartialEq)]
enum Route {
    Direct,
    Socks5 { host: String, port: u16 },
}
fn select_process_source(mut get: impl FnMut(&str) -> Option<OsString>) -> Result<Route, Error> {
    if get("USERIO_CONNECTION_SECRETS_DIR").is_some_and(|s| s.to_str() != Some(ROOT)) {
        return Err(Error::MissingBinding);
    }
    let proxy = get("USERIO_MAX_SOCKS").unwrap_or_default();
    let proxy = proxy.to_str().ok_or(Error::Incompatible)?.trim();
    if proxy.is_empty() {
        return Ok(Route::Direct);
    }
    let (host, port) = proxy.rsplit_once(':').ok_or(Error::Incompatible)?;
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|n| *n != 0)
        .ok_or(Error::Incompatible)?;
    if host.is_empty()
        || host.chars().any(|c| c.is_control() || c.is_whitespace())
        || host.contains(['/', '@'])
    {
        return Err(Error::Incompatible);
    }
    Ok(Route::Socks5 {
        host: host.to_owned(),
        port,
    })
}
struct PreparedMaxPoll<'p, 'a, 'owner, 'store> {
    source: &'p RetainedMaxPoll<'a, 'owner, 'store>,
    vault: ProtectedVault,
    record: VaultRecord,
    route: Route,
    tls: RetainedTlsPolicy,
}
impl<'p, 'a, 'owner, 'store> PreparedMaxPoll<'p, 'a, 'owner, 'store> {
    fn prepare(source: &'p RetainedMaxPoll<'a, 'owner, 'store>) -> Result<Self, Error> {
        source.recheck()?;
        let route = select_process_source(|k| std::env::var_os(k))?;
        let tls = RetainedTlsPolicy::select(&route)?;
        let vault = ProtectedVault::select(&source.row.reference)?;
        let record = read_record(&vault, &source.row)?;
        let prepared = Self {
            source,
            vault,
            record,
            route,
            tls,
        };
        prepared.recheck()?;
        Ok(prepared)
    }
    fn recheck(&self) -> Result<(), Error> {
        self.source.recheck()?;
        if self.route != select_process_source(|k| std::env::var_os(k))?
            || !self
                .record
                .same(&read_record(&self.vault, &self.source.row)?)
        {
            return Err(Error::Changed);
        }
        self.tls.recheck(&self.route)?;
        self.source.recheck()
    }
    // Actual fixed native WSS constructor, private until an admitted
    // worker and durable readback/ingress are bound. No arbitrary TLS,
    // route or transport is accepted from a caller.
    fn selected_session(&self) -> Result<MaxSession<'_, MaxWebConnector>, Error> {
        self.recheck()?;
        let connector = self.tls.connector(&self.route)?;
        self.recheck()?;
        make_session(&self.record, connector)
    }

    /// Actual selected native read source, still no production worker or
    /// durable ingress receipt. The handle can observe one catalog peer at
    /// a time, never an arbitrary peer/cursor supplied by its caller.
    fn begin_personal_poll<'s>(
        &'s self,
    ) -> Result<SelectedMaxPersonalPoll<'s, 'p, 'a, 'owner, 'store>, Error> {
        let mut verify = || self.recheck().map_err(|_| SessionError::Configuration);
        let poll = self
            .selected_session()?
            .start_personal_poll(unix_ms, &mut verify)
            .map_err(|_| Error::MissingBinding)?;
        Ok(SelectedMaxPersonalPoll {
            prepared: self,
            poll,
        })
    }
}
fn unix_ms() -> Result<i64, SessionError> {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| SessionError::Configuration)?;
    i64::try_from(elapsed.as_millis()).map_err(|_| SessionError::Configuration)
}
struct SelectedMaxPersonalPoll<'s, 'p, 'a, 'owner, 'store> {
    prepared: &'s PreparedMaxPoll<'p, 'a, 'owner, 'store>,
    poll: PersonalPoll<'s, MaxWebConnector>,
}
impl<'s, 'p, 'a, 'owner, 'store> SelectedMaxPersonalPoll<'s, 'p, 'a, 'owner, 'store> {
    fn next(&mut self) -> Result<Option<ObservedSelectedMax<'s, 'p, 'a, 'owner, 'store>>, Error> {
        let prepared = self.prepared;
        let mut verify = || prepared.recheck().map_err(|_| SessionError::Configuration);
        let mut cursor = |peer| {
            prepared
                .source
                .read_personal_cursor(peer)
                .map_err(|_| SessionError::Configuration)
        };
        let raw = self
            .poll
            .next(unix_ms, &mut verify, &mut cursor)
            .map_err(|_| Error::MissingBinding)?;
        let Some(raw) = raw else { return Ok(None) };
        prepared.recheck()?;
        let page = project_personal_ingress(
            &raw,
            &prepared.source.row.account_id,
            &prepared.source.row.max_user_id,
        )
        .map_err(|_| Error::Incompatible)?;
        prepared.recheck()?;
        Ok(Some(ObservedSelectedMax { prepared, page }))
    }
}

fn make_session<C: ConnectSocket>(
    record: &VaultRecord,
    connector: C,
) -> Result<MaxSession<'_, C>, Error> {
    MaxSession::new(connector, record.identity()).map_err(|_| Error::Incompatible)
}

use super::super::configured_inbound_write::{
    page::{
        stage_complete_text_page, CompleteTextIngressRow, DurableTextPageReceipt,
        MaxIngressAttachment, SelectedPageCursor, StagedCompleteTextPage,
    },
    stage_message_ingress_checked, InboundMessageRow, InboundWriteError, SelectedIngressAccount,
    StagedMessageRows,
};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use userio_max_adapter::personal_ingress::{project_personal_ingress, ProjectedPersonalPage};

impl RetainedMaxPoll<'_, '_, '_> {
    fn verify_personal_writer(
        &self,
        db: &Connection,
        page: &ProjectedPersonalPage,
        expected_cursor: Option<&str>,
        existing_only: bool,
    ) -> Result<(), InboundWriteError> {
        use InboundWriteError::{Scope, Unsupported};
        if page.account_ref != self.row.account_id || page.own_id != self.row.max_user_id {
            return Err(Scope);
        }
        let mut stmt=db.prepare("SELECT provider,can_read,enabled,credential_ref FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2")?;
        let mut results = stmt.query(params![self.row.user_id, self.row.account_id])?;
        let row = results.next()?.ok_or(Scope)?;
        let current: (String, i64, i64, String) =
            (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
        if current.0 != "max"
            || current.1 != 1
            || current.2 != 1
            || current.3 != self.row.reference
            || results.next()?.is_some()
        {
            return Err(Scope);
        }
        let peer = page.peer_id.to_string();
        let key = format!("max-personal:{}:{peer}", self.row.account_id);
        let mut stmt=db.prepare("SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key=?2 COLLATE BINARY LIMIT 2")?;
        let mut results = stmt.query(params![self.row.user_id, key])?;
        let current = results.next()?.map(|r| r.get::<_, String>(0)).transpose()?;
        if current.as_deref() != expected_cursor || results.next()?.is_some() {
            return Err(Scope);
        }
        // The complete stage owns canonical first-contact resolution and
        // exact kind/route/readback. Row-only evidence still requires an
        // existing selected conversation.
        if !existing_only {
            return Ok(());
        }
        let key = format!("max:{}:{peer}", self.row.account_id);
        let mut stmt=db.prepare("SELECT conversation_kind,conversation_key FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND source='max' COLLATE BINARY AND account_ref=?2 COLLATE BINARY AND peer_id=?3 COLLATE BINARY LIMIT 2")?;
        let mut results = stmt.query(params![self.row.user_id, self.row.account_id, peer])?;
        let row = results.next()?.ok_or(Unsupported)?;
        let kind: String = row.get(0)?;
        let actual_key: String = row.get(1)?;
        if kind != page.kind || actual_key != key || results.next()?.is_some() {
            return Err(Scope);
        }
        Ok(())
    }
    fn stored_personal(
        &self,
        db: &Connection,
        message_id: &str,
    ) -> Result<bool, InboundWriteError> {
        let mut stmt=db.prepare("SELECT message_id FROM main.messages WHERE user_id=?1 COLLATE BINARY AND source='max' COLLATE BINARY AND message_id=?2 COLLATE BINARY AND deleted_at IS NULL LIMIT 2")?;
        let mut results = stmt.query(params![self.row.user_id, message_id])?;
        let present = results.next()?.is_some();
        if results.next()?.is_some() {
            return Err(InboundWriteError::Conflict);
        }
        Ok(present)
    }
    fn selected_rows<'a>(
        &self,
        db: &Connection,
        page: &'a ProjectedPersonalPage,
        peer: &'a str,
        complete: bool,
    ) -> Result<Vec<InboundMessageRow<'a>>, InboundWriteError> {
        use InboundWriteError::{Scope, Unsupported};
        if page.rows.is_empty() || (!complete && page.rows.iter().any(|r| r.attachments_present)) {
            return Err(Unsupported);
        }
        let prior = match page.prior_cursor.as_deref() {
            None | Some("") => 0,
            Some(value) => value.trim().parse::<i64>().map_err(|_| Scope)?,
        };
        let mut rows = Vec::with_capacity(page.rows.len());
        let mut seen = std::collections::BTreeSet::new();
        for row in &page.rows {
            if row.native_message_id == 0
                || row.message_id
                    != format!("{}|{peer}:{}", self.row.account_id, row.native_message_id)
                || !seen.insert(row.message_id.as_str())
                || row.reconciliation_required
                    != (page.prior_cursor.is_none() || row.timestamp_ms < prior)
                || row.attachments_present != !row.attachments.is_empty()
                || (row.body.is_empty() && !row.attachments_present)
                || !row.received_at.is_finite()
                || row.received_at <= 0.0
            {
                return Err(Scope);
            }
            // Exact legacy already-stored observation on the same held tx.
            // CID is retained in the private projection only, never becomes
            // message key/outbox receipt or claim of SMTP/MAX delivery.
            let reconciliation =
                row.reconciliation_required || self.stored_personal(db, &row.message_id)?;
            rows.push(InboundMessageRow {
                message_id: &row.message_id,
                peer_id: peer,
                sender: &row.sender,
                body: &row.body,
                direction: row.direction,
                received_at: row.received_at,
                sender_is_bot: false,
                edited_at: row.edited_at,
                provider_read: None,
                provider_reply_to: &row.provider_reply_to,
                provider_thread_id: "",
                reconciliation,
                attachments_present: row.attachments_present,
            });
        }
        Ok(rows)
    }
    fn verify_personal_scope(
        &self,
        db: &Connection,
        page: &ProjectedPersonalPage,
        existing_only: bool,
    ) -> Result<(), InboundWriteError> {
        self.recheck().map_err(|_| InboundWriteError::Scope)?;
        if self
            .read_personal_cursor(page.peer_id)
            .map_err(|_| InboundWriteError::Scope)?
            != page.prior_cursor
        {
            return Err(InboundWriteError::Scope);
        }
        self.verify_personal_writer(db, page, page.prior_cursor.as_deref(), existing_only)
    }
    /// Ordinary row evidence only. Never commit or advance this as a
    /// complete poll page; use the complete supported effect instead when
    /// all selected raw observations are canonicalizable.
    fn stage_personal_rows(
        &self,
        tx: &mut Transaction<'_>,
        page: &ProjectedPersonalPage,
        guard: &mut impl FnMut(&Connection) -> Result<(), InboundWriteError>,
    ) -> Result<StagedMessageRows, InboundWriteError> {
        self.verify_personal_scope(tx, page, true)?;
        guard(tx)?;
        let peer = page.peer_id.to_string();
        let rows = self.selected_rows(tx, page, &peer, false)?;
        stage_message_ingress_checked(
            tx,
            self.store,
            self.owner,
            SelectedIngressAccount::Max {
                account_ref: &self.row.account_id,
                credential_ref: &self.row.reference,
                peer_id: &peer,
            },
            &rows,
            |db| {
                self.verify_personal_scope(db, page, true)?;
                guard(db)
            },
        )
    }
    /// A complete supported text-page CAS is staged inside the same held
    /// writer savepoint only AFTER all selected message/conversation/
    /// contact/workspace/attachment effects and their readback. No external ACK,
    /// active writer commit, or durable post-commit readback is provided.
    fn stage_complete_personal_page(
        &self,
        tx: &mut Transaction<'_>,
        page: &ProjectedPersonalPage,
        guard: &mut impl FnMut(&Connection) -> Result<(), InboundWriteError>,
    ) -> Result<StagedCompleteTextPage, InboundWriteError> {
        if page.skipped != 0 || page.raw_count != page.rows.len() || page.rows.is_empty() {
            return Err(InboundWriteError::Unsupported);
        }
        let prior = match page.prior_cursor.as_deref() {
            None | Some("") => 0,
            Some(value) => value
                .trim()
                .parse::<i64>()
                .map_err(|_| InboundWriteError::Scope)?,
        };
        let maximum = page
            .rows
            .iter()
            .map(|r| r.timestamp_ms)
            .max()
            .ok_or(InboundWriteError::Unsupported)?;
        if page.candidate_cursor != page.reached.then_some(maximum.max(prior)) {
            return Err(InboundWriteError::Scope);
        }
        self.verify_personal_scope(tx, page, false)?;
        guard(tx)?;
        let peer = page.peer_id.to_string();
        let attachments = page
            .rows
            .iter()
            .map(|row| {
                row.attachments
                    .iter()
                    .map(|att| MaxIngressAttachment {
                        kind: &att.kind,
                        content_type: att.content_type.as_deref(),
                        filename: att.filename.as_deref(),
                        size: att.size,
                        src: att.src.as_deref(),
                        attachment_id: att.attachment_id.as_deref(),
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let rows = self
            .selected_rows(tx, page, &peer, true)?
            .into_iter()
            .zip(attachments.iter())
            .map(|(message, attachments)| CompleteTextIngressRow {
                message,
                sender_name: "",
                conversation_title: &page.title,
                conversation_kind: page.kind,
                attachments,
            })
            .collect::<Vec<_>>();
        stage_complete_text_page(
            tx,
            self.store,
            self.owner,
            SelectedIngressAccount::Max {
                account_ref: &self.row.account_id,
                credential_ref: &self.row.reference,
                peer_id: &peer,
            },
            &rows,
            SelectedPageCursor::Max {
                prior: page.prior_cursor.as_deref(),
                candidate: page.candidate_cursor,
            },
            |db| {
                // Same legacy configured owner branch: route_allowed returns
                // true only for the durable current owner. The shared
                // complete page owns exact first-contact key/kind and
                // persisted policy; this is not worker activation.
                self.verify_personal_scope(db, page, false)?;
                guard(db)
            },
        )
    }
    fn verify_complete_personal_page(
        &self,
        staged: StagedCompleteTextPage,
        db: &Connection,
        page: &ProjectedPersonalPage,
        guard: &mut impl FnMut(&Connection) -> Result<(), InboundWriteError>,
    ) -> Result<DurableTextPageReceipt, InboundWriteError> {
        let peer = page.peer_id.to_string();
        let key = format!("max-personal:{}:{peer}", self.row.account_id);
        let candidate = page.candidate_cursor.map(|value| value.to_string());
        let expected = candidate.as_deref().or(page.prior_cursor.as_deref());
        if staged.cursor_readback().0 != key || staged.cursor_readback().1 != expected {
            return Err(InboundWriteError::Readback);
        }
        staged.verify_committed(
            db,
            self.store,
            self.owner,
            SelectedIngressAccount::Max {
                account_ref: &self.row.account_id,
                credential_ref: &self.row.reference,
                peer_id: &peer,
            },
            |reader| {
                self.recheck().map_err(|_| InboundWriteError::Scope)?;
                if self
                    .read_personal_cursor(page.peer_id)
                    .map_err(|_| InboundWriteError::Scope)?
                    .as_deref()
                    != expected
                {
                    return Err(InboundWriteError::Readback);
                }
                self.verify_personal_writer(reader, page, expected, false)?;
                guard(reader)
            },
        )
    }
}

struct ObservedSelectedMax<'s, 'p, 'a, 'owner, 'store> {
    prepared: &'s PreparedMaxPoll<'p, 'a, 'owner, 'store>,
    page: ProjectedPersonalPage,
}
struct StagedSelectedMaxRows<'o, 's, 'p, 'a, 'owner, 'store> {
    observation: &'o ObservedSelectedMax<'s, 'p, 'a, 'owner, 'store>,
    rows: StagedMessageRows,
}
struct StagedSelectedMaxComplete<'o, 's, 'p, 'a, 'owner, 'store> {
    observation: &'o ObservedSelectedMax<'s, 'p, 'a, 'owner, 'store>,
    staged: StagedCompleteTextPage,
}
impl<'s, 'p, 'a, 'owner, 'store> ObservedSelectedMax<'s, 'p, 'a, 'owner, 'store> {
    fn stage_message_rows<'o>(
        &'o self,
        tx: &mut Transaction<'_>,
    ) -> Result<StagedSelectedMaxRows<'o, 's, 'p, 'a, 'owner, 'store>, InboundWriteError> {
        let rows = self
            .prepared
            .source
            .stage_personal_rows(tx, &self.page, &mut |_| {
                self.prepared
                    .recheck()
                    .map_err(|_| InboundWriteError::Scope)
            })?;
        Ok(StagedSelectedMaxRows {
            observation: self,
            rows,
        })
    }
    fn stage_complete_text<'o>(
        &'o self,
        tx: &mut Transaction<'_>,
    ) -> Result<StagedSelectedMaxComplete<'o, 's, 'p, 'a, 'owner, 'store>, InboundWriteError> {
        let staged =
            self.prepared
                .source
                .stage_complete_personal_page(tx, &self.page, &mut |_| {
                    self.prepared
                        .recheck()
                        .map_err(|_| InboundWriteError::Scope)
                })?;
        Ok(StagedSelectedMaxComplete {
            observation: self,
            staged,
        })
    }
}

impl StagedSelectedMaxComplete<'_, '_, '_, '_, '_, '_> {
    fn verify_committed(
        self,
        db: &Connection,
    ) -> Result<DurableTextPageReceipt, InboundWriteError> {
        let observation = self.observation;
        observation.prepared.source.verify_complete_personal_page(
            self.staged,
            db,
            &observation.page,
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
use super::{retain_selected_max, ReadStore, SelectedMaxSlot, VerifiedConfiguredOwner};

/// Run a single selected actual provider slot from the retained activated
/// writer. Each nonempty supported page is committed and then reobserved.
/// No caller-supplied transport, secret, peer, cursor or retry authority.
pub(crate) fn run_selected_max_slot<'a, 'owner, 'store>(
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedMaxSlot<'a, 'owner, 'store>,
    writer: &mut Connection,
) -> Result<ConnectedSlotRunReceipt, ConnectedSlotRunFailure> {
    let mut verified = ConnectedSlotRunReceipt::default();
    let source = retain_selected_max(store, owner, slot).map_err(|e| {
        verified.failure(match e {
            Error::Changed => Failure::CustodyChanged,
            _ => Failure::SourceUnavailable,
        })
    })?;
    let prepared = PreparedMaxPoll::prepare(&source).map_err(|e| {
        verified.failure(match e {
            Error::Changed => Failure::CustodyChanged,
            _ => Failure::SourceUnavailable,
        })
    })?;
    let mut poll = prepared.begin_personal_poll().map_err(|e| {
        verified.failure(match e {
            Error::Changed => Failure::CustodyChanged,
            _ => Failure::ObservationFailed,
        })
    })?;
    while let Some(observation) = poll.next().map_err(|e| {
        verified.failure(match e {
            Error::Changed => Failure::CustodyChanged,
            _ => Failure::ObservationFailed,
        })
    })? {
        let page = &observation.page;
        if page.raw_count == 0
            && page.rows.is_empty()
            && page.skipped == 0
            && page.candidate_cursor.is_none()
        {
            verified.empty_pages += 1;
            continue;
        }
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
    }
    Ok(verified)
}

#[cfg(test)]
#[path = "configured_max_vault_source_tests.rs"]
mod tests;
