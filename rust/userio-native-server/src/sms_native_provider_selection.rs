//! Dormant exact SMS worker process configuration. Protected core/SMS role
//! custody is the source. Same configured API/gateway key comparison is not
//! authentication or account admission. No real client, scope or sink receipt.
use std::collections::BTreeMap;
use subtle::ConstantTimeEq;
use userio_provider_http::sms_inbound::{ExistingSmsReadConfig, SmsInboundHttpClient};

pub(super) struct SelectedSmsRole {
    poll_interval_seconds: f64,
    gateway_config: ExistingSmsReadConfig,
    binding: Result<SmsInboundHttpClient, MissingBinding>,
}

struct MissingBinding;

fn legacy_trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}
fn same_secret(left: &str, right: &str) -> bool {
    !left.is_empty() && bool::from(left.as_bytes().ct_eq(right.as_bytes()))
}

impl SelectedSmsRole {
    /// Exact existing generated core and SMS role fields only. Core's legacy
    /// build_service strips URL/token; worker passes original values and the
    /// gateway strips trailing slashes only. Refuse mismatches, not select an
    /// alternate credential. No environment leaves this module.
    pub(super) fn from_protected_roles(
        core: &BTreeMap<String, String>,
        sms: &BTreeMap<String, String>,
    ) -> Result<Self, ()> {
        let interval = sms
            .get("USERIO_SMS_POLL_INTERVAL_SECONDS")
            .map(String::as_str)
            .unwrap_or("5")
            .trim()
            .parse::<f64>()
            .map_err(|_| ())?;
        let ingress = sms
            .get("USERIO_INGRESS_URL")
            .map(String::as_str)
            .unwrap_or("http://127.0.0.1:18093");
        if !interval.is_finite() || interval <= 0.0 || ingress != "http://127.0.0.1:18093" {
            return Err(());
        }
        let core_url = legacy_trim(core.get("USERIO_SMS_GATEWAY_URL").ok_or(())?);
        let core_token = legacy_trim(core.get("USERIO_SMS_GATEWAY_TOKEN").ok_or(())?);
        let worker_url = sms.get("USERIO_SMS_GATEWAY_URL").ok_or(())?;
        let worker_token = sms.get("USERIO_SMS_GATEWAY_TOKEN").ok_or(())?;
        let core_api = legacy_trim(core.get("USERIO_API_TOKEN").ok_or(())?);
        let worker_api = sms.get("USERIO_API_TOKEN").ok_or(())?;
        if core_url.is_empty()
            || worker_url.trim_end_matches('/') != core_url.trim_end_matches('/')
            || !same_secret(core_token, worker_token)
            || !same_secret(core_api, worker_api)
        {
            return Err(());
        }
        let gateway_config = ExistingSmsReadConfig {
            url: worker_url.clone(),
            token: worker_token.clone(),
        }
        .checked()
        .map_err(|_| ())?;
        Ok(Self {
            poll_interval_seconds: interval,
            gateway_config,
            // A matching protected configuration pair does not prove the
            // verified registered owner/account or real sink binding.
            binding: Err(MissingBinding),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn env() -> BTreeMap<String, String> {
        [
            ("USERIO_SMS_GATEWAY_URL", "https://fixture.invalid/sms/"),
            ("USERIO_SMS_GATEWAY_TOKEN", "fictional-gateway"),
            ("USERIO_API_TOKEN", "fictional-sink"),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .collect()
    }
    #[test]
    fn exact_matching_protected_role_pair_without_binding() {
        let core = env();
        let mut sms = env();
        let got = SelectedSmsRole::from_protected_roles(&core, &sms)
            .ok()
            .unwrap();
        assert_eq!(got.poll_interval_seconds, 5.0);
        assert!(got.binding.is_err());
        sms.insert("USERIO_SMS_POLL_INTERVAL_SECONDS".into(), " 7.5 ".into());
        assert_eq!(
            SelectedSmsRole::from_protected_roles(&core, &sms)
                .ok()
                .unwrap()
                .poll_interval_seconds,
            7.5
        );
        for value in ["NaN", "inf", "0", "-1", "bad"] {
            sms.insert("USERIO_SMS_POLL_INTERVAL_SECONDS".into(), value.into());
            assert!(SelectedSmsRole::from_protected_roles(&core, &sms).is_err());
        }
        sms = env();
        sms.insert("USERIO_INGRESS_URL".into(), "http://other.invalid".into());
        assert!(SelectedSmsRole::from_protected_roles(&core, &sms).is_err());
    }
    #[test]
    fn gateway_and_sink_mismatch_or_missing_refuse_not_bind() {
        let core = env();
        for key in [
            "USERIO_SMS_GATEWAY_URL",
            "USERIO_SMS_GATEWAY_TOKEN",
            "USERIO_API_TOKEN",
        ] {
            let mut sms = env();
            sms.insert(key.into(), "different-fictional".into());
            assert!(SelectedSmsRole::from_protected_roles(&core, &sms).is_err());
            sms.remove(key);
            assert!(SelectedSmsRole::from_protected_roles(&core, &sms).is_err());
        }
        let mut both = env();
        both.insert("USERIO_SMS_GATEWAY_URL".into(), "file:///fixture".into());
        assert!(SelectedSmsRole::from_protected_roles(&both, &both).is_err());
    }
}
