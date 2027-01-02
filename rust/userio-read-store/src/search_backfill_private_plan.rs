//! Pure bounded candidate proposal, not an index writer or completion proof.
//! A future trusted same-owner source must provide complete coherent facts in
//! legacy contact SELECT result order (legacy has no ORDER BY for contacts).
//! This module does not acquire such a source or access any database.
use std::collections::{BTreeMap, HashMap, HashSet};
use userio_core::search_raw_normalize::normalize_search_text;

#[derive(Debug)]
pub(crate) struct Contact<'a> {
    pub owner: &'a str,
    pub id: &'a str,
    pub source: &'a str,
    pub sender: &'a str,
    pub identity: Option<&'a str>,
    pub account: &'a str,
    pub peer: &'a str,
}
#[derive(Debug)]
pub(crate) struct Name<'a> {
    pub owner: &'a str,
    pub source: &'a str,
    pub sender: &'a str,
    pub name: &'a str,
}
#[derive(Debug)]
pub(crate) struct Profile<'a> {
    pub owner: &'a str,
    pub conversation: &'a str,
    pub fields: [&'a str; 4],
}
#[derive(Debug)]
pub(crate) struct Message<'a> {
    pub owner: &'a str,
    pub conversation: &'a str,
    pub rowid: i64,
    pub sender: &'a str,
    pub body: &'a str,
    pub deleted: bool,
}
#[derive(Debug)]
pub(crate) struct ExistingDocument<'a> {
    pub owner: &'a str,
    pub conversation: &'a str,
    pub kind: &'a str,
    pub message_rowid: Option<i64>,
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Candidate {
    Contact {
        conversation: String,
        text: String,
    },
    Message {
        conversation: String,
        rowid: i64,
        text: String,
    },
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    ExistingMarkerObserved,
    Candidates(Vec<Candidate>),
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct IncoherentFacts;

/// Existing marker observation is only a legacy no-work decision. Empty or
/// short candidates do not prove global completion, authorize writes, or
/// supply an owner identity. No cross-owner batches are accepted here.
pub(crate) fn plan(
    owner: &str,
    marker: Option<&str>,
    requested_limit: i64,
    contacts: &[Contact<'_>],
    names: &[Name<'_>],
    profiles: &[Profile<'_>],
    messages: &[Message<'_>],
    documents: &[ExistingDocument<'_>],
) -> Result<Plan, IncoherentFacts> {
    if owner.is_empty() {
        return Err(IncoherentFacts);
    }
    let mut ids = HashSet::new();
    for contact in contacts {
        if contact.owner != owner || contact.id.is_empty() || !ids.insert(contact.id) {
            return Err(IncoherentFacts);
        }
    }
    let mut name_by_key: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
    for name in names {
        if name.owner != owner
            || name_by_key
                .entry(name.source)
                .or_default()
                .insert(name.sender, name.name)
                .is_some()
        {
            return Err(IncoherentFacts);
        }
    }
    let mut profile_by_id = HashMap::new();
    for profile in profiles {
        if profile.owner != owner
            || profile_by_id
                .insert(profile.conversation, profile.fields)
                .is_some()
        {
            return Err(IncoherentFacts);
        }
    }
    let mut rowids = HashMap::new();
    for message in messages {
        if message.owner != owner
            || !ids.contains(message.conversation)
            || rowids.insert(message.rowid, message.conversation).is_some()
        {
            return Err(IncoherentFacts);
        }
    }
    let mut existing_contacts = HashSet::new();
    let mut existing_messages = HashSet::new();
    for doc in documents {
        if doc.owner != owner || !ids.contains(doc.conversation) {
            return Err(IncoherentFacts);
        }
        if doc.kind == "contact" && !existing_contacts.insert(doc.conversation) {
            return Err(IncoherentFacts);
        }
        if let Some(rowid) = doc.message_rowid {
            if rowids.get(&rowid).copied() != Some(doc.conversation)
                || !existing_messages.insert(rowid)
            {
                return Err(IncoherentFacts);
            }
        }
    }
    if marker == Some("1") {
        return Ok(Plan::ExistingMarkerObserved);
    }

    let limit = requested_limit.clamp(1, 10_000) as usize;
    let mut candidates = Vec::new();
    // Do not impose a new contact sort: caller's observed order is required.
    for contact in contacts
        .iter()
        .filter(|c| !existing_contacts.contains(c.id))
        .take(limit)
    {
        let address;
        let name_key = if matches!(contact.source, "max" | "phone" | "vk" | "yandex")
            && !contact.account.is_empty()
            && !contact.peer.is_empty()
        {
            address = format!("chat:{}:{}", contact.account, contact.peer);
            address.as_str()
        } else {
            contact.sender
        };
        let name = name_by_key
            .get(contact.source)
            .and_then(|names| names.get(name_key))
            .copied()
            .unwrap_or("");
        let profile = profile_by_id.get(contact.id).copied().unwrap_or([""; 4]);
        let raw = [
            contact.sender,
            contact.identity.unwrap_or(""),
            name,
            profile[0],
            profile[1],
            profile[2],
            profile[3],
        ]
        .join(" ");
        candidates.push(Candidate::Contact {
            conversation: contact.id.to_owned(),
            text: normalize_search_text(&raw),
        });
    }
    let remaining = limit - candidates.len();
    if remaining != 0 {
        // Retain at most the remaining budget, in exact rowid order.
        let mut missing = BTreeMap::new();
        for message in messages
            .iter()
            .filter(|m| !m.deleted && !existing_messages.contains(&m.rowid))
        {
            missing.insert(message.rowid, message);
            if missing.len() > remaining {
                missing.pop_last();
            }
        }
        for message in missing.into_values() {
            candidates.push(Candidate::Message {
                conversation: message.conversation.to_owned(),
                rowid: message.rowid,
                text: normalize_search_text(&format!("{} {}", message.body, message.sender)),
            });
        }
    }
    Ok(Plan::Candidates(candidates))
}

#[cfg(test)]
#[path = "search_backfill_private_plan_tests.rs"]
mod tests;
