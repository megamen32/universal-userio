//! Exact nonsecret registered Telegram history capability discovery policy
//! from ConnectorRegistry.connectors/has_account/advertised/select_with_capabilities.
//! Inputs are already externally observed same account scoped declarations,
//! never request fields. No connector object, registry lookup, provider call,
//! credential, permission or actual dispatch is produced here.
use super::Target;
use crate::{connector_capabilities::declared_capabilities, telegram_replay_readback::Equality};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Declaration<'a> {
    // Existing local finite or HTTP declaration normalized to JSON array form.
    Advertised(&'a Value),
    Forbidden,
    Unavailable,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum LinkedPresence {
    Present,
    Absent,
    Unavailable,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum LinkedCurrent<'a> {
    Found(Declaration<'a>),
    Missing,
    Unavailable,
}

#[derive(Debug)]
pub(crate) enum RegistryObservation<'a> {
    // Explicit configured key wins even when there are zero connectors.
    Configured(&'a [Declaration<'a>]),
    // Only when the configured key is known absent. Legacy has_account first
    // observes linked presence; advertised then observes the current lookup.
    NoConfigured {
        first: LinkedPresence,
        current: LinkedCurrent<'a>,
    },
    Unavailable,
}

pub(crate) struct DiscoveryFacts<'a> {
    pub target: &'a Target<'a>,
    pub snapshot: &'a RegistryObservation<'a>,
    pub owner: Equality,
    pub account: Equality,
    pub source: Equality,
    pub peer: Equality,
    pub read_scope: Equality,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Observation<'a> {
    ScopeRefused,
    ScopeUnavailable,
    Forbidden,
    Unavailable,
    UnsupportedOperation,
    Ambiguous {
        count: usize,
    },
    // Exact index in the one existing discovery and its retained declaration.
    // These are not a connector handle, admission or a route to dispatch.
    Unique {
        slot: usize,
        declaration: &'a Value,
        capabilities: BTreeSet<&'a str>,
    },
}

/// Exact ordered discovery plus fixed history_page operation selection. Do not
/// stop at the first matching declaration; a later unavailable/forbidden
/// declaration aborts the legacy discovery before selection.
pub(crate) fn observe<'a>(
    target: &'a Target<'a>,
    snapshot: &'a RegistryObservation<'a>,
    facts: &DiscoveryFacts<'a>,
) -> Observation<'a> {
    if !std::ptr::eq(target, facts.target) || !std::ptr::eq(snapshot, facts.snapshot) {
        return Observation::ScopeRefused;
    }
    let scope = [
        facts.owner,
        facts.account,
        facts.source,
        facts.peer,
        facts.read_scope,
    ];
    if scope.contains(&Equality::Different) {
        return Observation::ScopeRefused;
    }
    if scope.contains(&Equality::Unavailable) {
        return Observation::ScopeUnavailable;
    }
    let declarations = match snapshot {
        RegistryObservation::Configured(rows) => *rows,
        RegistryObservation::NoConfigured {
            first: LinkedPresence::Present,
            current: LinkedCurrent::Found(current),
        } => std::slice::from_ref(current),
        RegistryObservation::NoConfigured {
            first: LinkedPresence::Present,
            current: LinkedCurrent::Missing,
        } => &[],
        _ => return Observation::Unavailable,
    };
    let mut count = 0;
    let mut selected = None;
    for (slot, declaration) in declarations.iter().enumerate() {
        let declaration = match declaration {
            Declaration::Advertised(value) => *value,
            Declaration::Forbidden => return Observation::Forbidden,
            Declaration::Unavailable => return Observation::Unavailable,
        };
        let Some(capabilities) = declared_capabilities(declaration) else {
            return Observation::Unavailable;
        };
        if capabilities.contains("history_page") {
            count += 1;
            if selected.is_none() {
                selected = Some((slot, declaration, capabilities));
            }
        }
    }
    match (count, selected) {
        (0, _) => Observation::UnsupportedOperation,
        (1, Some((slot, declaration, capabilities))) => Observation::Unique {
            slot,
            declaration,
            capabilities,
        },
        _ => Observation::Ambiguous { count },
    }
}

#[cfg(test)]
#[path = "telegram_history_registry_selection_tests.rs"]
mod tests;
