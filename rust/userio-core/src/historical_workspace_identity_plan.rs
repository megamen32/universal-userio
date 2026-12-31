//! Private pure planning of the legacy historical workspace metadata pass.
//! The caller would need a trusted, complete same-owner occupancy snapshot
//! after earlier explicit identity recovery, and the actual observed order
//! of the legacy Telegram candidate SELECT. No producer of those facts is
//! installed here. Missing, guessed or noncanonical identity is refused.
//! The result is only proposed metadata and ambiguity observations: no data
//! changes, merge, exclusion write, eligibility, marker, access or admission.
use crate::peer_identity::{conversation_key, PeerLexemes};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HistoricalKind {
    Direct,
    Group,
    Channel,
    Unknown,
    TelegramBot,
}

#[derive(Clone, Copy)]
struct ExplicitHistoricalRow<'a> {
    owner: &'a str,
    id: &'a str,
    current_key: &'a str,
    source: &'a str,
    account_ref: &'a str,
    peer_id: &'a str,
    // Legacy WhatsApp classification inspects sender. Accept that condition
    // only when it equals the already explicit provider peer, never a
    // display name or a guessed address.
    sender: &'a str,
    kind: HistoricalKind,
}

/// Exact same-owner occupancy and the original candidate order are separate
/// facts. An arbitrary title sort, parsed message prefix, or guessed missing
/// peer must not stand in for the actual legacy ordered selection.
struct ExplicitOrderedSnapshot<'a> {
    owner: &'a str,
    rows: &'a [ExplicitHistoricalRow<'a>],
    observed_telegram_order: &'a [&'a str],
}

#[derive(Eq, PartialEq)]
#[cfg_attr(test, derive(Debug))]
struct MetadataProposal<'a> {
    owner: &'a str,
    id: &'a str,
    original_key: &'a str,
    proposed_key: String,
    original_kind: HistoricalKind,
    proposed_kind: HistoricalKind,
    // This observes the legacy ambiguous branch only. It is not a request
    // to change an exclusion, rule, event or permission.
    legacy_ambiguity_observed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MetadataPlanError {
    MissingExplicitMetadata,
    ForeignOwner,
    UnsupportedPeer,
    UnverifiedWhatsappSender,
    DuplicateIdentity,
    CandidateOrderMismatch,
    OccupancyMismatch,
}

fn explicit_lexeme(value: &str) -> bool {
    !value.is_empty()
        && value.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
            == value
}

fn canonical_telegram_peer(peer: &str) -> bool {
    let digits = peer.strip_prefix('-').unwrap_or(peer);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

fn ascii_prefix(value: &str, prefix: &str) -> bool {
    value
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn ascii_suffix(value: &str, suffix: &str) -> bool {
    value
        .len()
        .checked_sub(suffix.len())
        .and_then(|start| value.get(start..))
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

/// Exact supported metadata classification rules for an already explicit
/// row. No message-prefix inference, account recovery, sender guessing or
/// positive workspace policy decision is performed.
fn proposed_kind(row: &ExplicitHistoricalRow<'_>) -> Result<HistoricalKind, MetadataPlanError> {
    use HistoricalKind::*;
    if row.kind != Unknown {
        return Ok(row.kind);
    }
    if row.source == "telegram" {
        // With the already validated canonical ASCII peer, the legacy
        // positive numeric-peer predicate is exactly non-negative here.
        return Ok(if row.peer_id.starts_with('-') {
            Unknown
        } else {
            Direct
        });
    }
    if matches!(
        row.source,
        "mail" | "email" | "gmail" | "sms" | "phone" | "chatgpt" | "max"
    ) || ascii_prefix(row.source, "gmail:")
        || ascii_prefix(row.source, "chatgpt:")
    {
        return Ok(Direct);
    }
    if row.source == "whatsapp" {
        if row.sender != row.peer_id {
            return Err(MetadataPlanError::UnverifiedWhatsappSender);
        }
        if ascii_suffix(row.peer_id, "@g.us") {
            return Ok(Group);
        }
        if ascii_suffix(row.peer_id, "@s.whatsapp.net") || ascii_suffix(row.peer_id, "@lid") {
            return Ok(Direct);
        }
    }
    Ok(Unknown)
}

fn exact_telegram_key(row: &ExplicitHistoricalRow<'_>) -> String {
    // Reuse the existing pure persisted-key branch. The validations above
    // guarantee the exact explicit Telegram branch, not its sender fallback.
    conversation_key(PeerLexemes {
        source: row.source,
        account_ref: row.account_ref,
        peer_id: row.peer_id,
        sender: "",
        sender_folded: "",
        telegram_numeric_peer: true,
        native_sms: false,
    })
}

fn propose_explicit_metadata<'a>(
    snapshot: &ExplicitOrderedSnapshot<'a>,
) -> Result<Vec<MetadataProposal<'a>>, MetadataPlanError> {
    if !explicit_lexeme(snapshot.owner) {
        return Err(MetadataPlanError::MissingExplicitMetadata);
    }
    let mut ids = BTreeMap::<&str, usize>::new();
    let mut occupants = BTreeMap::<String, usize>::new();
    let mut keys = Vec::with_capacity(snapshot.rows.len());
    let mut kinds = Vec::with_capacity(snapshot.rows.len());
    let mut ambiguity = vec![false; snapshot.rows.len()];
    let mut telegram_count = 0;
    for (index, row) in snapshot.rows.iter().enumerate() {
        if row.owner != snapshot.owner {
            return Err(MetadataPlanError::ForeignOwner);
        }
        if !explicit_lexeme(row.id)
            || row.current_key.is_empty()
            || !explicit_lexeme(row.source)
            || !explicit_lexeme(row.account_ref)
            || !explicit_lexeme(row.peer_id)
        {
            return Err(MetadataPlanError::MissingExplicitMetadata);
        }
        if row.source == "telegram" {
            if !canonical_telegram_peer(row.peer_id) {
                return Err(MetadataPlanError::UnsupportedPeer);
            }
            telegram_count += 1;
        }
        if ids.insert(row.id, index).is_some()
            || occupants
                .insert(row.current_key.to_owned(), index)
                .is_some()
        {
            return Err(MetadataPlanError::DuplicateIdentity);
        }
        keys.push(row.current_key.to_owned());
        kinds.push(proposed_kind(row)?);
    }
    if snapshot.observed_telegram_order.len() != telegram_count {
        return Err(MetadataPlanError::CandidateOrderMismatch);
    }
    let mut groups = Vec::<(String, Vec<usize>)>::new();
    let mut group_index = BTreeMap::<String, usize>::new();
    let mut seen_candidates = BTreeSet::new();
    for candidate in snapshot.observed_telegram_order {
        let index = *ids
            .get(*candidate)
            .ok_or(MetadataPlanError::CandidateOrderMismatch)?;
        let row = &snapshot.rows[index];
        if row.source != "telegram" || !seen_candidates.insert(index) {
            return Err(MetadataPlanError::CandidateOrderMismatch);
        }
        let key = exact_telegram_key(row);
        if let Some(group) = group_index.get(&key) {
            groups[*group].1.push(index);
        } else {
            group_index.insert(key.clone(), groups.len());
            groups.push((key, vec![index]));
        }
    }

    // Python targets preserves insertion order from the original SELECT,
    // and each singleton rekey can move an occupant before later groups.
    // Simulate that occupancy in memory only. An ambiguous group never
    // merges rows or changes its member keys; the current exact occupant
    // is included in the observed ambiguity just like the legacy branch.
    for (target, members) in groups {
        let occupied = occupants.get(&target).copied();
        if members.len() == 1 && (occupied.is_none() || occupied == Some(members[0])) {
            let index = members[0];
            if keys[index] != target {
                if occupants.remove(&keys[index]) != Some(index)
                    || occupants.insert(target.clone(), index).is_some()
                {
                    return Err(MetadataPlanError::OccupancyMismatch);
                }
                keys[index] = target;
            }
        } else {
            for index in members.into_iter().chain(occupied) {
                kinds[index] = HistoricalKind::Unknown;
                ambiguity[index] = true;
            }
        }
    }

    Ok(snapshot
        .rows
        .iter()
        .enumerate()
        .zip(keys)
        .map(|((index, row), key)| MetadataProposal {
            owner: row.owner,
            id: row.id,
            original_key: row.current_key,
            proposed_key: key,
            original_kind: row.kind,
            proposed_kind: kinds[index],
            legacy_ambiguity_observed: ambiguity[index],
        })
        .collect())
}

#[cfg(test)]
#[path = "historical_workspace_identity_plan_tests.rs"]
mod tests;

/// Descriptive, already projected facts for the existing historical planner.
/// This core API is pure and makes no claim that its caller has authenticated
/// an owner, observed a complete catalogue, or may apply a proposed value.
#[derive(Clone, Copy)]
pub struct HistoricalKeyFacts<'a> {
    pub owner: &'a str,
    pub id: &'a str,
    pub current_key: &'a str,
    pub source: &'a str,
    pub account_ref: &'a str,
    pub peer_id: &'a str,
    pub sender: &'a str,
    pub current_kind: &'a str,
}

/// Only key and ambiguity metadata is returned from the existing planner.
/// No classification value, exclusion action, or eligibility is exported.
#[derive(Debug, Eq, PartialEq)]
pub struct HistoricalKeyProjection {
    pub owner: String,
    pub id: String,
    pub original_key: String,
    pub proposed_key: String,
    pub legacy_ambiguity_observed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoricalKeyProjectionError {
    MissingExplicitMetadata,
    ForeignOwner,
    UnsupportedPeer,
    UnverifiedWhatsappSender,
    DuplicateIdentity,
    CandidateOrderMismatch,
    OccupancyMismatch,
    UnsupportedKind,
}

impl From<MetadataPlanError> for HistoricalKeyProjectionError {
    fn from(error: MetadataPlanError) -> Self {
        match error {
            MetadataPlanError::MissingExplicitMetadata => Self::MissingExplicitMetadata,
            MetadataPlanError::ForeignOwner => Self::ForeignOwner,
            MetadataPlanError::UnsupportedPeer => Self::UnsupportedPeer,
            MetadataPlanError::UnverifiedWhatsappSender => Self::UnverifiedWhatsappSender,
            MetadataPlanError::DuplicateIdentity => Self::DuplicateIdentity,
            MetadataPlanError::CandidateOrderMismatch => Self::CandidateOrderMismatch,
            MetadataPlanError::OccupancyMismatch => Self::OccupancyMismatch,
        }
    }
}

/// Reuse the existing strict canonical planner and observed-order occupancy
/// simulation, unchanged. The owner here is only an asserted metadata label;
/// downstream callers must supply their independently retained owner facts.
pub fn project_historical_keys(
    owner: &str,
    rows: &[HistoricalKeyFacts<'_>],
    observed_telegram_order: &[&str],
) -> Result<Vec<HistoricalKeyProjection>, HistoricalKeyProjectionError> {
    let explicit = rows
        .iter()
        .map(|row| {
            let kind = match row.current_kind {
                "direct" => HistoricalKind::Direct,
                "group" => HistoricalKind::Group,
                "channel" => HistoricalKind::Channel,
                "unknown" => HistoricalKind::Unknown,
                "telegram_bot" => HistoricalKind::TelegramBot,
                _ => return Err(HistoricalKeyProjectionError::UnsupportedKind),
            };
            Ok(ExplicitHistoricalRow {
                owner: row.owner,
                id: row.id,
                current_key: row.current_key,
                source: row.source,
                account_ref: row.account_ref,
                peer_id: row.peer_id,
                sender: row.sender,
                kind,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let proposed = propose_explicit_metadata(&ExplicitOrderedSnapshot {
        owner,
        rows: &explicit,
        observed_telegram_order,
    })?;
    Ok(proposed
        .into_iter()
        .map(|row| HistoricalKeyProjection {
            owner: row.owner.to_owned(),
            id: row.id.to_owned(),
            original_key: row.original_key.to_owned(),
            proposed_key: row.proposed_key,
            legacy_ambiguity_observed: row.legacy_ambiguity_observed,
        })
        .collect())
}
