//! Candidate-only legacy phone conversation-key fallback from already observed
//! exact owner/account/key facts. No call lookup, phone values, DB or routing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AliasObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) old_id: &'a str,
    // Observed absence means no alias, not a failed lookup.
    pub(crate) canonical_id: Option<&'a str>,
    // For an observed alias, require separately verified same-owner target existence.
    pub(crate) canonical_target_exists: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CanonicalAccountObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) id: &'a str,
    // None is an observed missing canonical row, not an unbound account.
    pub(crate) account_ref: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DirectKeyObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) id: &'a str,
    pub(crate) exact_key_matches: bool,
    pub(crate) alias: Option<AliasObservation<'a>>,
    pub(crate) canonical_account: Option<CanonicalAccountObservation<'a>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FirstFallbackObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) joined_owner: &'a str,
    pub(crate) id: &'a str,
    pub(crate) joined_id: &'a str,
    pub(crate) source: &'a str,
    // Exact equality against already verified call-key suffix; not the value.
    pub(crate) sender_matches: bool,
    pub(crate) account_ref: &'a str,
    pub(crate) alias: Option<AliasObservation<'a>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedSelection<T> {
    Absent,
    First(T),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SelectionOrigin {
    Direct,
    HistoricalFallback,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ObservedConversationCandidate<'a> {
    pub(crate) id: &'a str,
    pub(crate) origin: SelectionOrigin,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum PhoneKeyFactsError {
    MissingObservation,
    IncoherentObservation,
    UnverifiedCanonicalAccount,
}

fn one_alias<'a>(
    owner: &str,
    id: &'a str,
    observation: Option<AliasObservation<'a>>,
) -> Result<&'a str, PhoneKeyFactsError> {
    let alias = observation.ok_or(PhoneKeyFactsError::MissingObservation)?;
    if id.is_empty()
        || alias.owner != owner
        || alias.old_id != id
        || alias.canonical_id.is_some_and(str::is_empty)
    {
        return Err(PhoneKeyFactsError::IncoherentObservation);
    }
    if alias.canonical_id.is_some() && alias.canonical_target_exists != Some(true) {
        return Err(PhoneKeyFactsError::UnverifiedCanonicalAccount);
    }
    Ok(alias.canonical_id.unwrap_or(id))
}

fn matching_account(requested: Option<&str>, observed: &str) -> bool {
    requested.is_none_or(|account| observed.is_empty() || observed == account)
}

/// The caller must have already bound every observation to the exact same
/// phone key, owner and requested account. None means unavailable observation;
/// ObservedSelection::Absent means an actual successful no-row observation.
/// Fallback takes the first actual legacy LIMIT 1 result, without inventing a
/// sort, searching other accounts, or selecting from untrusted alternatives.
/// This is only metadata; a native authorized producer is still missing.
pub(crate) fn select_phone_key_candidate<'a>(
    owner: &str,
    requested_account: Option<&str>,
    direct: Option<ObservedSelection<DirectKeyObservation<'a>>>,
    fallback: Option<ObservedSelection<FirstFallbackObservation<'a>>>,
) -> Result<Option<ObservedConversationCandidate<'a>>, PhoneKeyFactsError> {
    use PhoneKeyFactsError::*;
    if owner.is_empty() {
        return Err(IncoherentObservation);
    }
    if let ObservedSelection::First(row) = direct.ok_or(MissingObservation)? {
        if row.owner != owner || !row.exact_key_matches {
            return Err(IncoherentObservation);
        }
        let canonical = one_alias(owner, row.id, row.alias)?;
        let account_matches = if requested_account.is_some() {
            let account = row.canonical_account.ok_or(MissingObservation)?;
            if account.owner != owner || account.id != canonical {
                return Err(IncoherentObservation);
            }
            // Legacy allowed a missing canonical account row to pass this
            // branch. No candidate can establish its account in that case.
            // Keep the unresolved producer boundary instead of inferring it.
            matching_account(
                requested_account,
                account.account_ref.ok_or(UnverifiedCanonicalAccount)?,
            )
        } else {
            true
        };
        if account_matches {
            return Ok(Some(ObservedConversationCandidate {
                id: canonical,
                origin: SelectionOrigin::Direct,
            }));
        }
    }

    match fallback.ok_or(MissingObservation)? {
        ObservedSelection::Absent => Ok(None),
        ObservedSelection::First(row) => {
            if row.owner != owner
                || row.joined_owner != owner
                || row.id != row.joined_id
                || row.source != "phone"
                || !row.sender_matches
                || !matching_account(requested_account, row.account_ref)
            {
                return Err(IncoherentObservation);
            }
            Ok(Some(ObservedConversationCandidate {
                id: one_alias(owner, row.id, row.alias)?,
                origin: SelectionOrigin::HistoricalFallback,
            }))
        }
    }
}

#[cfg(test)]
#[path = "phone_key_fallback_selection_tests.rs"]
mod tests;
