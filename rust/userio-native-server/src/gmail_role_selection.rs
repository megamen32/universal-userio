//! Dormant fixed generated Gmail worker source, not a mailbox or credential
//! binding. Legacy default binary's image symlink resolves to existing native
//! fixed executable; alternate configured paths are unproved/refused.
use std::collections::BTreeMap;
use userio_core::native_himalaya_read::HIMALAYA_READ_EXECUTABLE;
pub(super) const ACCOUNTS_FILE: &str = "/var/lib/universal-userio/gmail-accounts.txt";
const MAIL_CONFIG: &str = "/home/roomhacker/.config/himalaya/config.toml";
pub(super) struct SelectedGmailRole {
    executable: &'static str,
    accounts_file: &'static str,
    config_file: &'static str,
    interval_seconds: f64,
    limit: i64,
    snapshot_size: i64,
    backoff_seconds: f64,
}
impl SelectedGmailRole {
    pub(super) fn poll_parameters(&self) -> (f64, i64, i64, f64) {
        (
            self.interval_seconds,
            self.limit,
            self.snapshot_size,
            self.backoff_seconds,
        )
    }
    pub(super) fn from_protected_role(env: &BTreeMap<String, String>) -> Result<Self, ()> {
        let get = |key: &str| env.get(key).map(String::as_str);
        let binary = get("USERIO_HIMALAYA_BIN").unwrap_or("/home/roomhacker/.cargo/bin/himalaya");
        if !matches!(
            binary,
            "/home/roomhacker/.cargo/bin/himalaya" | HIMALAYA_READ_EXECUTABLE
        ) || get("USERIO_GMAIL_ACCOUNTS_FILE").unwrap_or(ACCOUNTS_FILE) != ACCOUNTS_FILE
            || get("USERIO_HIMALAYA_CONFIG").unwrap_or(MAIL_CONFIG) != MAIL_CONFIG
            || get("USERIO_INGRESS_URL").unwrap_or("http://127.0.0.1:18093")
                != "http://127.0.0.1:18093"
        {
            return Err(());
        }
        let interval_seconds = get("USERIO_GMAIL_POLL_INTERVAL_SECONDS")
            .unwrap_or("60")
            .trim()
            .parse::<f64>()
            .map_err(|_| ())?;
        let backoff_seconds = get("USERIO_GMAIL_MAX_BACKOFF_SECONDS")
            .unwrap_or("60")
            .trim()
            .parse::<f64>()
            .map_err(|_| ())?;
        let limit = get("USERIO_GMAIL_POLL_LIMIT")
            .unwrap_or("100")
            .trim()
            .parse::<i64>()
            .map_err(|_| ())?;
        let snapshot_size = get("USERIO_GMAIL_SNAPSHOT_SIZE")
            .unwrap_or("500")
            .trim()
            .parse::<i64>()
            .map_err(|_| ())?;
        if !interval_seconds.is_finite()
            || interval_seconds <= 0.0
            || !backoff_seconds.is_finite()
            || backoff_seconds <= 0.0
            || !(1..=10_000).contains(&limit)
            || !(1..=10_000).contains(&snapshot_size)
        {
            return Err(());
        }
        Ok(Self {
            executable: HIMALAYA_READ_EXECUTABLE,
            accounts_file: ACCOUNTS_FILE,
            config_file: MAIL_CONFIG,
            interval_seconds,
            limit,
            snapshot_size,
            backoff_seconds,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_supported_defaults_and_config_rejection() {
        let mut env = BTreeMap::new();
        let got = SelectedGmailRole::from_protected_role(&env).unwrap();
        assert_eq!(
            (
                got.interval_seconds,
                got.limit,
                got.snapshot_size,
                got.backoff_seconds
            ),
            (60., 100, 500, 60.)
        );
        assert_eq!(got.executable, HIMALAYA_READ_EXECUTABLE);
        env.insert("USERIO_GMAIL_POLL_LIMIT".into(), "21".into());
        assert_eq!(
            SelectedGmailRole::from_protected_role(&env).unwrap().limit,
            21
        );
        env.insert("USERIO_GMAIL_ACCOUNTS_FILE".into(), "/unproved".into());
        assert!(SelectedGmailRole::from_protected_role(&env).is_err());
    }
}
