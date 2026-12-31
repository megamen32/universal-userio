//! Exact legacy inbound conversation lookup ordering, based only on previously
//! observed scoped metadata. No new identity, routing, admission or database.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LookupKind {
    PrimaryKey,
    EmailAddressAlias,
    OldPhoneKey,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedLookup<'a> {
    Absent,
    Found(&'a str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ResolutionScope<'a> {
    pub(crate) owner: &'a str,
    pub(crate) source: &'a str,
    pub(crate) account_ref: &'a str,
    // Existing validated envelope's peer truthiness, no peer value.
    pub(crate) peer_present: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ResolutionObservation<'a> {
    pub(crate) scope: ResolutionScope<'a>,
    pub(crate) kind: LookupKind,
    // The trusted producer already compared the exact normalized selected key
    // or alias for this lookup to the retained input. No raw key is needed.
    pub(crate) exact_selector_matches: bool,
    pub(crate) outcome: ObservedLookup<'a>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ResolutionCandidate<'a> {
    Existing { id: &'a str, origin: LookupKind },
    // The legacy caller would derive a new deterministic id at this point.
    // No id is generated here and this is not permission to create anything.
    RequiresNewCandidate,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ResolutionFactsError {
    MissingObservation,
    IncoherentObservation,
}

fn email_source(source: &str) -> bool {
    let source = source
        .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
        .to_lowercase();
    matches!(source.as_str(), "mail" | "email" | "gmail")
        || source.starts_with("gmail:")
        || source.starts_with("email:")
}

fn selected<'a>(
    scope: ResolutionScope<'_>,
    kind: LookupKind,
    observation: Option<ResolutionObservation<'a>>,
) -> Result<Option<ResolutionCandidate<'a>>, ResolutionFactsError> {
    use ResolutionFactsError::*;
    let observed = observation.ok_or(MissingObservation)?;
    if observed.scope != scope || observed.kind != kind || !observed.exact_selector_matches {
        return Err(IncoherentObservation);
    }
    match observed.outcome {
        ObservedLookup::Absent => Ok(None),
        ObservedLookup::Found(id) if !id.is_empty() => {
            Ok(Some(ResolutionCandidate::Existing { id, origin: kind }))
        }
        // Malformed empty stored IDs are not absence and cannot justify new
        // identity creation as an accidental fallback.
        ObservedLookup::Found(_) => Err(IncoherentObservation),
    }
}

/// Native admitted ingress and exact lookup observation producers remain
/// missing. The sequential legacy branches require a successful absence
/// observation before consulting the next applicable lookup. Later unrelated
/// observations cannot rescue a missing earlier one.
pub(crate) fn resolve_inbound_candidate<'a>(
    scope: ResolutionScope<'_>,
    primary: Option<ResolutionObservation<'a>>,
    email_alias: Option<ResolutionObservation<'a>>,
    old_phone: Option<ResolutionObservation<'a>>,
) -> Result<ResolutionCandidate<'a>, ResolutionFactsError> {
    if scope.owner.is_empty() || scope.source.is_empty() {
        return Err(ResolutionFactsError::IncoherentObservation);
    }
    if let Some(candidate) = selected(scope, LookupKind::PrimaryKey, primary)? {
        return Ok(candidate);
    }
    if email_source(scope.source) {
        if let Some(candidate) = selected(scope, LookupKind::EmailAddressAlias, email_alias)? {
            return Ok(candidate);
        }
    }
    // Unlike the email family check, the Python phone branch compares the
    // exact raw source string and checks account and peer truthiness.
    if scope.source == "phone" && !scope.account_ref.is_empty() && !scope.peer_present {
        if let Some(candidate) = selected(scope, LookupKind::OldPhoneKey, old_phone)? {
            return Ok(candidate);
        }
    }
    Ok(ResolutionCandidate::RequiresNewCandidate)
}

#[cfg(test)]
#[path = "inbound_conversation_resolution_tests.rs"]
mod tests;
