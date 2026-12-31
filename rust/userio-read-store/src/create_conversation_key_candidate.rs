//! Exact legacy dashboard create_conversation key prelude, not the general
//! inbound peer key algorithm and not a conversation writer.
use crate::AdmittedOwner;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CreateConversationLexemes<'a> {
    // Source and sender use the already retained Python strip() lexemes.
    pub(crate) source: &'a str,
    pub(crate) sender: &'a str,
    pub(crate) sender_folded: &'a str,
    // Legacy does not strip account_ref or peer_id in this method.
    pub(crate) account_ref: &'a str,
    pub(crate) peer_id: &'a str,
}

pub(crate) struct PreparedCreateKey<'a> {
    owner: &'a str,
    source: &'a str,
    sender: &'a str,
    account_ref: &'a str,
    peer_id: &'a str,
    key: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedExistingConversation<'a> {
    Absent,
    Found(&'a str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CreateKeyObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) source: &'a str,
    pub(crate) account_ref: &'a str,
    pub(crate) peer_id: &'a str,
    pub(crate) key: &'a str,
    pub(crate) existing: ObservedExistingConversation<'a>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum CreateKeyCandidate<'a> {
    Existing(&'a str),
    // Legacy would compute a new identifier here. This source must not
    // generate, reserve, create or grant access to such an identifier.
    RequiresNewCandidate,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum CreateKeyError {
    InvalidLexemes,
    MissingObservation,
    IncoherentObservation,
}

fn python_trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

/// Produce only the historical key from already admitted owner/context
/// lexemes. The native dashboard caller remains unavailable.
pub(crate) fn prepare_create_key<'a>(
    owner: &'a AdmittedOwner<'_>,
    p: CreateConversationLexemes<'a>,
) -> Result<PreparedCreateKey<'a>, CreateKeyError> {
    if p.source.is_empty()
        || p.sender.is_empty()
        || python_trim(p.source) != p.source
        || python_trim(p.sender) != p.sender
    {
        return Err(CreateKeyError::InvalidLexemes);
    }
    let key = if p.source == "telegram" && !p.account_ref.is_empty() && !p.peer_id.is_empty() {
        // Unlike peer_identity::conversation_key, this legacy dashboard
        // method does not require the Telegram peer to be numeric.
        format!("telegram:{}:{}", p.account_ref, p.peer_id)
    } else if matches!(p.source, "mail" | "email" | "gmail") || p.source.starts_with("gmail:") {
        if p.sender_folded.is_empty() {
            return Err(CreateKeyError::InvalidLexemes);
        }
        format!("email:{}", p.sender_folded)
    } else {
        format!("{}:{}", p.source, p.sender)
    };
    Ok(PreparedCreateKey {
        owner: owner.user_id(),
        source: p.source,
        sender: p.sender,
        account_ref: p.account_ref,
        peer_id: p.peer_id,
        key,
    })
}

impl PreparedCreateKey<'_> {
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    /// The caller must supply a successful exact legacy lookup observation,
    /// not an arbitrary returned id or shared account inference.
    pub(crate) fn select_candidate<'r>(
        &self,
        observed: Option<CreateKeyObservation<'r>>,
    ) -> Result<CreateKeyCandidate<'r>, CreateKeyError> {
        let o = observed.ok_or(CreateKeyError::MissingObservation)?;
        if o.owner != self.owner
            || o.source != self.source
            || o.account_ref != self.account_ref
            || o.peer_id != self.peer_id
            || o.key != self.key
        {
            return Err(CreateKeyError::IncoherentObservation);
        }
        match o.existing {
            ObservedExistingConversation::Absent => Ok(CreateKeyCandidate::RequiresNewCandidate),
            ObservedExistingConversation::Found(id) if !id.is_empty() => {
                Ok(CreateKeyCandidate::Existing(id))
            }
            ObservedExistingConversation::Found(_) => Err(CreateKeyError::IncoherentObservation),
        }
    }
}

#[cfg(test)]
#[path = "create_conversation_key_candidate_tests.rs"]
mod tests;

// Fixed private statement only; actual writer and ID authority remain absent.
#[path = "create_conversation_insert_source.rs"]
pub(crate) mod insert_source;

// Conservative readback proposal only; no writer or update authority.
#[path = "create_conversation_readback.rs"]
pub(crate) mod readback;

// Pure legacy owner/key identifier, shared with ingress. This produces no
// permission or write receipt; a real selected writer still checks key/id.
pub(crate) fn deterministic_local_id(owner:&str,key:&str)->String{
    use sha2::{Digest,Sha256};
    let digest=format!("{:x}",Sha256::digest(format!("{owner}\0{key}").as_bytes()));
    format!("conv_{}",&digest[..24])
}
#[path="create_conversation_effect.rs"]
pub(crate) mod effect;
