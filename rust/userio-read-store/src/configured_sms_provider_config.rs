//! Same-store configured owner and exact current default enrollment retain the
//! current primary-process legacy gateway config and private fixed history
//! client binding. No sink authority, transport operation or client export.
use super::{
    check_current_default, selected_legacy_owner, LegacyOwnerSelection,
    ObservedConfiguredSmsDefault, SmsEnrollmentObservationError,
};
use std::ffi::OsString;
use subtle::ConstantTimeEq;
use userio_core::sms_gateway_inbound::ExistingInboundScope;
use userio_provider_http::sms_inbound::{ExistingSmsReadConfig, SmsInboundHttpClient};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SmsConfigSelectionError {
    Enrollment(SmsEnrollmentObservationError),
    InvalidConfiguration,
    Changed,
    ReadUnavailable,
}

fn select_checked_gateway(
    mut select: impl FnMut(&str) -> Option<OsString>,
) -> Result<ExistingSmsReadConfig, SmsConfigSelectionError> {
    use SmsConfigSelectionError::InvalidConfiguration;
    fn text(value: Option<OsString>) -> Result<String, SmsConfigSelectionError> {
        let value = value
            .ok_or(InvalidConfiguration)?
            .into_string()
            .map_err(|_| InvalidConfiguration)?;
        let trimmed =
            value.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'));
        if trimmed.is_empty() {
            return Err(InvalidConfiguration);
        }
        Ok(trimmed.to_owned())
    }
    // Existing runtime.build_service selects and strips exactly this pair.
    // Missing, partial, blank or malformed is unavailable rather than an
    // implicit default gateway or a credential from another provider.
    let url = text(select("USERIO_SMS_GATEWAY_URL"))?;
    let token = text(select("USERIO_SMS_GATEWAY_TOKEN"))?;
    ExistingSmsReadConfig { url, token }
        .checked()
        .map_err(|_| InvalidConfiguration)
}

fn same_config(left: &ExistingSmsReadConfig, right: &ExistingSmsReadConfig) -> bool {
    left.url == right.url && bool::from(left.token.as_bytes().ct_eq(right.token.as_bytes()))
}

/// Private source-owned config; no getter, public constructor, Debug,
/// serialization, scope constructor or client/ingress receipt.
pub(crate) struct CheckedConfiguredSmsProvider<'a, 'owner, 'store> {
    enrollment: &'a ObservedConfiguredSmsDefault<'owner, 'store>,
    config: ExistingSmsReadConfig,
}

impl<'owner, 'store> ObservedConfiguredSmsDefault<'owner, 'store> {
    /// Actual current primary process selection, not the separate protected
    /// supervisor manifest. Only the same retained owner/default observation
    /// can select this source; even then ingress/gateway binding remains absent.
    pub(crate) fn prepare_current_process_sms_provider_config<'a>(
        &'a self,
    ) -> Result<CheckedConfiguredSmsProvider<'a, 'owner, 'store>, SmsConfigSelectionError> {
        self.recheck()
            .map_err(SmsConfigSelectionError::Enrollment)?;
        let config = select_checked_gateway(|name| std::env::var_os(name))?;
        self.recheck()
            .map_err(SmsConfigSelectionError::Enrollment)?;
        let reselected = select_checked_gateway(|name| std::env::var_os(name))?;
        if !same_config(&config, &reselected) {
            return Err(SmsConfigSelectionError::Changed);
        }
        Ok(CheckedConfiguredSmsProvider {
            enrollment: self,
            config,
        })
    }
}

impl CheckedConfiguredSmsProvider<'_, '_, '_> {
    pub(crate) fn recheck(&self) -> Result<(), SmsConfigSelectionError> {
        self.enrollment
            .recheck()
            .map_err(SmsConfigSelectionError::Enrollment)?;
        let current = select_checked_gateway(|name| std::env::var_os(name))?;
        if !same_config(&self.config, &current) {
            return Err(SmsConfigSelectionError::Changed);
        }
        Ok(())
    }
}

/// Retain the checked source and exact existing client internally, not an
/// exported scope/handle or a sink. Future read caller must recheck the whole
/// proof before any effect; this stage has no read operation.
pub(crate) struct BoundConfiguredSmsHistoryClient<'a, 'owner, 'store> {
    proof: CheckedConfiguredSmsProvider<'a, 'owner, 'store>,
    client: SmsInboundHttpClient,
}

impl<'a, 'owner, 'store> CheckedConfiguredSmsProvider<'a, 'owner, 'store> {
    fn check_read_capability(&self) -> Result<(), SmsConfigSelectionError> {
        let observation = self
            .enrollment
            .store
            .observe_configured_capabilities(self.enrollment.owner)
            .map_err(|_| SmsConfigSelectionError::ReadUnavailable)?;
        if !observation
            .current_values()
            .map_err(|_| SmsConfigSelectionError::ReadUnavailable)?
            .read()
        {
            return Err(SmsConfigSelectionError::ReadUnavailable);
        }
        Ok(())
    }

    /// The actual fixed primary-process source is the only production
    /// entry point. No request-derived owner, credential or scope.
    pub(crate) fn bind_current_process_history_client(
        self,
    ) -> Result<BoundConfiguredSmsHistoryClient<'a, 'owner, 'store>, SmsConfigSelectionError> {
        self.recheck()?;
        let owner_selection = selected_legacy_owner(std::env::var_os("USERIO_SMS_USER_ID"))
            .map_err(SmsConfigSelectionError::Enrollment)?;
        let current = select_checked_gateway(|name| std::env::var_os(name))?;
        let bound = self.bind_checked(owner_selection, current)?;
        bound.proof.recheck()?;
        bound.proof.check_read_capability()?;
        Ok(bound)
    }

    fn bind_checked(
        self,
        owner_selection: LegacyOwnerSelection,
        current: ExistingSmsReadConfig,
    ) -> Result<BoundConfiguredSmsHistoryClient<'a, 'owner, 'store>, SmsConfigSelectionError> {
        if owner_selection != self.enrollment.selection || !same_config(&self.config, &current) {
            return Err(SmsConfigSelectionError::Changed);
        }
        check_current_default(
            self.enrollment.store,
            self.enrollment.owner,
            &owner_selection,
        )
        .map_err(SmsConfigSelectionError::Enrollment)?;
        self.check_read_capability()?;
        // Existing legacy native default account is the gateway-wide native
        // history branch, not APK/device scope. Exact account category and
        // selected same-store owner were reobserved above; no arbitrary
        // scope parameter or acknowledgement is accepted.
        let client = SmsInboundHttpClient::from_existing_config(
            current,
            ExistingInboundScope::GatewayAccount,
        )
        .map_err(|_| SmsConfigSelectionError::InvalidConfiguration)?;
        check_current_default(
            self.enrollment.store,
            self.enrollment.owner,
            &owner_selection,
        )
        .map_err(SmsConfigSelectionError::Enrollment)?;
        self.check_read_capability()?;
        Ok(BoundConfiguredSmsHistoryClient {
            proof: self,
            client,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn selected(
        url: Option<&str>,
        token: Option<&str>,
    ) -> Result<ExistingSmsReadConfig, SmsConfigSelectionError> {
        select_checked_gateway(|name| match name {
            "USERIO_SMS_GATEWAY_URL" => url.map(OsString::from),
            "USERIO_SMS_GATEWAY_TOKEN" => token.map(OsString::from),
            _ => panic!("unexpected source"),
        })
    }
    #[test]
    fn exact_existing_pair_trim_and_no_credential_fallback() {
        let a = selected(Some(" https://fixture.invalid/sms/ "), Some(" fictional "))
            .ok()
            .unwrap();
        let b = selected(Some("https://fixture.invalid/sms/"), Some("fictional"))
            .ok()
            .unwrap();
        assert!(same_config(&a, &b));
        let other = selected(
            Some("https://fixture.invalid/sms/"),
            Some("different-fictional"),
        )
        .ok()
        .unwrap();
        assert!(!same_config(&a, &other));
        for (url, token) in [
            (None, Some("fictional")),
            (Some("https://fixture.invalid"), None),
            (Some(" "), Some("fictional")),
            (Some("file:///fixture"), Some("fictional")),
            (Some("https://fixture.invalid"), Some("fictional\r\nvalue")),
        ] {
            assert!(selected(url, token).is_err());
        }
    }
    #[test]
    fn actual_same_store_owner_default_and_read_gate_required_before_client_construction() {
        use crate::{configured_auth_match::configured_service_match, ReadStore};
        use rusqlite::Connection;
        fn fixture(read: &str) -> ReadStore {
            let connection = Connection::open_in_memory().unwrap();
            connection.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT,created_at REAL);
                CREATE TABLE settings(key TEXT,value TEXT);
                CREATE TABLE legacy_default_account_enrollments(user_id TEXT,provider TEXT);
                CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,can_reply INTEGER,enabled INTEGER,credential_ref TEXT);
                CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
                INSERT INTO users VALUES('fictional-owner','fixture-display','owner',1);
                INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
                INSERT INTO legacy_default_account_enrollments VALUES('fictional-owner','sms');
                INSERT INTO provider_accounts VALUES('fictional-owner','sms','sms',1,1,1,'sms-native:default');").unwrap();
            connection
                .execute(
                    "INSERT INTO user_preferences VALUES('fictional-owner','capability:read',?1,0)",
                    [read],
                )
                .unwrap();
            connection.execute_batch("PRAGMA query_only=ON").unwrap();
            ReadStore { connection }
        }
        for read in ["true", "false"] {
            let store = fixture(read);
            let matched = configured_service_match("Bearer fictional-sms", "fictional-sms")
                .unwrap()
                .unwrap();
            let owner = store.observe_configured_owner(matched).unwrap();
            let observed = owner
                .observe_selected_sms_default(&store, LegacyOwnerSelection::Default)
                .unwrap();
            let make = || {
                selected(Some("https://fixture.invalid/sms"), Some("fictional"))
                    .ok()
                    .unwrap()
            };
            let proof = CheckedConfiguredSmsProvider {
                enrollment: &observed,
                config: make(),
            };
            let result = proof.bind_checked(LegacyOwnerSelection::Default, make());
            if read == "true" {
                assert!(result.is_ok());
            } else {
                assert!(matches!(
                    result,
                    Err(SmsConfigSelectionError::ReadUnavailable)
                ));
            }
            let proof = CheckedConfiguredSmsProvider {
                enrollment: &observed,
                config: make(),
            };
            assert!(matches!(
                proof.bind_checked(LegacyOwnerSelection::Explicit("other".into()), make()),
                Err(SmsConfigSelectionError::Changed)
            ));
        }
    }
}

#[path = "configured_sms_history_read.rs"]
mod history_read;
pub(crate) use history_read::run_selected_sms_history;
