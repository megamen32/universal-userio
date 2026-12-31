//! Same-store configured owner and exact current default enrollment retain the
//! current primary-process legacy gateway config. No gateway scope or sink
//! authority is created; no client or transport operation can escape here.
use super::{ObservedConfiguredSmsDefault, SmsEnrollmentObservationError};
use std::ffi::OsString;
use subtle::ConstantTimeEq;
use userio_provider_http::sms_inbound::ExistingSmsReadConfig;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SmsConfigSelectionError {
    Enrollment(SmsEnrollmentObservationError),
    InvalidConfiguration,
    Changed,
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
}
