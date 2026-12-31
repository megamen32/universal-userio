//! Dormant exact SMS worker process configuration facts. The already selected
//! protected role is the only source; provider and ingress principal binding
//! remain missing. This feature never creates a client or makes a request.
use userio_provider_http::sms_inbound::SmsInboundHttpClient;

pub(super) struct SelectedSmsRole {
    poll_interval_seconds: f64,
    binding: Result<SmsInboundHttpClient, MissingBinding>,
}

struct MissingBinding;

impl SelectedSmsRole {
    pub(super) fn from_protected_role(
        interval: Option<&str>,
        ingress: Option<&str>,
        gateway_configured: bool,
        sink_configured: bool,
    ) -> Result<Self, ()> {
        // Legacy main selects float interval default 5. Restrict to finite
        // positive intervals rather than inventing a busy loop.
        let interval = interval
            .unwrap_or("5")
            .trim()
            .parse::<f64>()
            .map_err(|_| ())?;
        if !interval.is_finite()
            || interval <= 0.0
            || ingress.unwrap_or("http://127.0.0.1:18093") != "http://127.0.0.1:18093"
            || !gateway_configured
            || !sink_configured
        {
            return Err(());
        }
        Ok(Self {
            poll_interval_seconds: interval,
            binding: Err(MissingBinding),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_nonsecret_legacy_selection_without_binding() {
        let got = SelectedSmsRole::from_protected_role(None, None, true, true)
            .ok()
            .unwrap();
        assert_eq!(got.poll_interval_seconds, 5.0);
        assert!(got.binding.is_err());
        let custom = SelectedSmsRole::from_protected_role(
            Some(" 7.5 "),
            Some("http://127.0.0.1:18093"),
            true,
            true,
        )
        .ok()
        .unwrap();
        assert_eq!(custom.poll_interval_seconds, 7.5);
        for value in ["NaN", "inf", "0", "-1", "bad"] {
            assert!(SelectedSmsRole::from_protected_role(Some(value), None, true, true).is_err());
        }
        assert!(SelectedSmsRole::from_protected_role(
            None,
            Some("http://other.invalid"),
            true,
            true
        )
        .is_err());
        assert!(SelectedSmsRole::from_protected_role(None, None, false, true).is_err());
        assert!(SelectedSmsRole::from_protected_role(None, None, true, false).is_err());
    }
}
