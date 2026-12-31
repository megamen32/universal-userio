//! Actual legacy configured default-owner selection and already-considered
//! enrollment metadata, behind same-store verified configured identity.
//! A consideration marker is not a grant or proof of a historical insertion.
//! No provider credential, gateway scope, ingress receipt, or write.
use super::{ConfiguredOwnerError, VerifiedConfiguredOwner};
use crate::ReadStore;
use rusqlite::params;
use std::ffi::OsString;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SmsEnrollmentObservationError {
    Owner(ConfiguredOwnerError),
    InvalidSelection,
    OwnerMismatch,
    DefaultOwnerUnavailable,
    MissingEnrollment,
    AmbiguousEnrollment,
    NotCurrentDefaultAccount,
    StoreUnavailable,
    Changed,
}

#[derive(Eq, PartialEq)]
enum LegacyOwnerSelection {
    Default,
    Explicit(String),
}

fn selected_legacy_owner(
    value: Option<OsString>,
) -> Result<LegacyOwnerSelection, SmsEnrollmentObservationError> {
    let Some(value) = value else {
        return Ok(LegacyOwnerSelection::Default);
    };
    let value = value
        .into_string()
        .map_err(|_| SmsEnrollmentObservationError::InvalidSelection)?;
    // Python .strip includes U+001C..U+001F as well as Unicode whitespace.
    let trimmed =
        value.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'));
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(SmsEnrollmentObservationError::InvalidSelection);
    }
    Ok(LegacyOwnerSelection::Explicit(trimmed.to_owned()))
}

const CURRENT_DEFAULT_QUERY: &str = "
    SELECT e.user_id,a.user_id,a.id,a.provider,a.can_read,a.can_reply,a.enabled,
           CASE WHEN typeof(a.credential_ref)='text'
                     AND a.credential_ref='sms-native:default' COLLATE BINARY THEN 1 ELSE 0 END
    FROM main.legacy_default_account_enrollments e
    LEFT JOIN main.provider_accounts a ON a.user_id=e.user_id COLLATE BINARY AND a.id='sms' COLLATE BINARY
    WHERE e.user_id=?1 COLLATE BINARY AND e.provider='sms' COLLATE BINARY LIMIT 2";

fn check_current_default(
    store: &ReadStore,
    owner: &VerifiedConfiguredOwner<'_>,
    selection: &LegacyOwnerSelection,
) -> Result<(), SmsEnrollmentObservationError> {
    use SmsEnrollmentObservationError::*;
    let facts = owner.current_identity(store).map_err(Owner)?;
    let expected = match selection {
        LegacyOwnerSelection::Default => {
            let earliest = owner
                .observe_earliest_bootstrap(store)
                .map_err(|_| DefaultOwnerUnavailable)?;
            if earliest.configured_facts().user_id() != facts.user_id() {
                return Err(DefaultOwnerUnavailable);
            }
            facts.user_id()
        }
        LegacyOwnerSelection::Explicit(user) => user.as_str(),
    };
    if facts.user_id() != expected {
        return Err(OwnerMismatch);
    }
    let mut statement = store
        .connection
        .prepare(CURRENT_DEFAULT_QUERY)
        .map_err(|_| StoreUnavailable)?;
    let mut rows = statement
        .query(params![expected])
        .map_err(|_| StoreUnavailable)?;
    let Some(row) = rows.next().map_err(|_| StoreUnavailable)? else {
        return Err(MissingEnrollment);
    };
    let marker: String = row.get(0).map_err(|_| StoreUnavailable)?;
    let account_owner: Option<String> = row.get(1).map_err(|_| StoreUnavailable)?;
    let account_id: Option<String> = row.get(2).map_err(|_| StoreUnavailable)?;
    let provider: Option<String> = row.get(3).map_err(|_| StoreUnavailable)?;
    let can_read: Option<i64> = row.get(4).map_err(|_| StoreUnavailable)?;
    let can_reply: Option<i64> = row.get(5).map_err(|_| StoreUnavailable)?;
    let enabled: Option<i64> = row.get(6).map_err(|_| StoreUnavailable)?;
    let category: i64 = row.get(7).map_err(|_| StoreUnavailable)?;
    if rows.next().map_err(|_| StoreUnavailable)?.is_some() {
        return Err(AmbiguousEnrollment);
    }
    if marker != expected
        || account_owner.as_deref() != Some(expected)
        || account_id.as_deref() != Some("sms")
        || provider.as_deref() != Some("sms")
        || can_read != Some(1)
        || can_reply != Some(1)
        || enabled != Some(1)
        || category != 1
    {
        return Err(NotCurrentDefaultAccount);
    }
    owner.current_identity(store).map_err(Owner)?;
    if matches!(selection, LegacyOwnerSelection::Default) {
        owner
            .observe_earliest_bootstrap(store)
            .map_err(|_| DefaultOwnerUnavailable)?;
    }
    Ok(())
}

pub(crate) struct ObservedConfiguredSmsDefault<'a, 's> {
    owner: &'a VerifiedConfiguredOwner<'s>,
    store: &'a ReadStore,
    selection: LegacyOwnerSelection,
}

impl<'s> VerifiedConfiguredOwner<'s> {
    /// Actual current-process configured-owner selection. This is deliberately
    /// dormant; no active runtime reads this variable or invokes enrollment.
    pub(crate) fn observe_configured_sms_default<'a>(
        &'a self,
        store: &'a ReadStore,
    ) -> Result<ObservedConfiguredSmsDefault<'a, 's>, SmsEnrollmentObservationError> {
        self.observe_selected_sms_default(
            store,
            selected_legacy_owner(std::env::var_os("USERIO_SMS_USER_ID"))?,
        )
    }

    fn observe_selected_sms_default<'a>(
        &'a self,
        store: &'a ReadStore,
        selection: LegacyOwnerSelection,
    ) -> Result<ObservedConfiguredSmsDefault<'a, 's>, SmsEnrollmentObservationError> {
        check_current_default(store, self, &selection)?;
        Ok(ObservedConfiguredSmsDefault {
            owner: self,
            store,
            selection,
        })
    }
}

impl ObservedConfiguredSmsDefault<'_, '_> {
    /// No scope export or client. Reobserve exact same owner/config and marker
    /// before a future authorized consumer can even consider provider binding.
    pub(crate) fn recheck(&self) -> Result<(), SmsEnrollmentObservationError> {
        if selected_legacy_owner(std::env::var_os("USERIO_SMS_USER_ID"))? != self.selection {
            return Err(SmsEnrollmentObservationError::Changed);
        }
        check_current_default(self.store, self.owner, &self.selection)
    }
}

#[cfg(test)]
#[path = "configured_sms_enrollment_observation_tests.rs"]
mod tests;

#[cfg(feature = "sms-native-provider-config")]
#[path = "configured_sms_provider_config.rs"]
mod provider_config;
#[cfg(feature = "sms-native-provider-config")]
pub(crate) use provider_config::run_selected_sms_history;
