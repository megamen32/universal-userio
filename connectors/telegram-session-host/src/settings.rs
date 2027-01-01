use anyhow::{ensure, Context, Result};
use std::{env, fs};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct BrokerSettings {
    pub(super) url: String,
    pub(super) consumer: String,
    pub(super) token: String,
}

pub(super) fn broker() -> Result<Option<BrokerSettings>> {
    let Some(consumer) = env::var("BROKER_CONSUMER").ok().filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let url = env::var("BROKER_URL").context("BROKER_URL")?;
    let file = env::var("BROKER_TOKEN_FILE").context("BROKER_TOKEN_FILE")?;
    let token = fs::read_to_string(file)
        .context("BROKER_TOKEN_FILE read")?
        .trim()
        .to_owned();
    ensure!(!token.is_empty(), "BROKER_TOKEN_FILE is empty");
    Ok(Some(BrokerSettings {
        url,
        consumer,
        token,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, sync::Mutex};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn unset_consumer_disables_discovery() {
        let _lock = ENV_LOCK.lock().unwrap();
        env::remove_var("BROKER_CONSUMER");
        assert!(broker().unwrap().is_none());
    }

    #[test]
    fn configured_settings_read_token() {
        let _lock = ENV_LOCK.lock().unwrap();
        let path = std::env::temp_dir().join(format!("tsh-token-{}", std::process::id()));
        fs::write(&path, "secret\n").unwrap();
        env::set_var("BROKER_CONSUMER", "autogram");
        env::set_var("BROKER_URL", "http://broker");
        env::set_var("BROKER_TOKEN_FILE", &path);
        assert_eq!(broker().unwrap().unwrap().consumer, "autogram");
        let _ = fs::remove_file(path);
        env::remove_var("BROKER_CONSUMER");
    }

    #[test]
    fn configured_settings_require_token_file() {
        let _lock = ENV_LOCK.lock().unwrap();
        env::set_var("BROKER_CONSUMER", "autogram");
        env::set_var("BROKER_URL", "http://broker");
        env::set_var("BROKER_TOKEN_FILE", "/does/not/exist");
        assert!(broker().is_err());
        env::remove_var("BROKER_CONSUMER");
    }
}
