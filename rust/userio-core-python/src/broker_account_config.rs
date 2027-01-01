//! Registration policy and lifecycle for broker-assigned Telegram accounts.
//! HTTP parsing stays at the Python boundary; authorization and persistence are
//! implemented here so the endpoint follows the Rust runtime ownership rule.
use pyo3::{
    prelude::*,
    types::{PyBool, PyDict, PyString},
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
pub(crate) struct Registration {
    pub(crate) token_id: String,
    pub(crate) secret: String,
    pub(crate) connector_url: String,
}

pub(crate) struct Request {
    pub(crate) consumer: String,
    pub(crate) host_account: String,
    pub(crate) account_ref: String,
    pub(crate) active: bool,
}

pub(crate) enum Reply {
    Error(&'static str),
    Success {
        account_ref: String,
        active: bool,
        id: Option<String>,
        connector_token: Option<String>,
        inbound_token: Option<String>,
    },
}

pub(crate) fn text(value: &Bound<'_, PyAny>) -> Option<String> {
    let value = value.cast_exact::<PyString>().ok()?;
    Some(value.to_str().ok()?.to_owned())
}

pub(crate) fn parse_request(value: &Bound<'_, PyAny>) -> PyResult<Option<Request>> {
    let Ok(fields) = value.cast_exact::<PyDict>() else {
        return Ok(None);
    };
    if fields.len() != 4 {
        return Ok(None);
    }
    let (mut consumer, mut host_account, mut account_ref, mut active) = (None, None, None, None);
    for (key, value) in fields.iter() {
        let Some(key) = text(&key) else {
            return Ok(None);
        };
        match key.as_str() {
            "consumer" if consumer.is_none() => consumer = text(&value),
            "host_account" if host_account.is_none() => host_account = text(&value),
            "account_ref" if account_ref.is_none() => account_ref = text(&value),
            "active" if active.is_none() => {
                let Ok(flag) = value.cast_exact::<PyBool>() else {
                    return Ok(None);
                };
                active = Some(flag.is_true());
            }
            _ => return Ok(None),
        }
    }
    Ok(match (consumer, host_account, account_ref, active) {
        (Some(consumer), Some(host_account), Some(account_ref), Some(active)) => Some(Request {
            consumer,
            host_account,
            account_ref,
            active,
        }),
        _ => None,
    })
}

pub(crate) fn configured_registrations() -> BTreeMap<String, Registration> {
    let raw = std::env::var("USERIO_BROKER_REGISTRATIONS").unwrap_or_default();
    let Ok(Value::Object(entries)) = serde_json::from_str::<Value>(&raw) else {
        return BTreeMap::new();
    };
    entries
        .into_iter()
        .filter_map(|(consumer, value)| {
            let token_id = value.get("token_id")?.as_str()?;
            let secret = value.get("secret")?.as_str()?;
            let connector_url = value.get("connector_url")?.as_str()?;
            if token_id.is_empty() || secret.is_empty() || connector_url.is_empty() {
                return None;
            }
            Some((
                consumer,
                Registration {
                    token_id: token_id.to_owned(),
                    secret: secret.to_owned(),
                    connector_url: connector_url.to_owned(),
                },
            ))
        })
        .collect()
}

pub(crate) fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        difference |= usize::from(
            left.get(index).copied().unwrap_or(0) ^ right.get(index).copied().unwrap_or(0),
        );
    }
    difference == 0
}

pub(crate) fn valid_connector_url(value: &str) -> bool {
    let Some((scheme, remainder)) = value.split_once("://") else {
        return false;
    };
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || remainder.contains('?')
        || remainder.contains('#')
    {
        return false;
    }
    let authority = remainder.split('/').next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') || authority.chars().any(char::is_whitespace)
    {
        return false;
    }
    if let Some(bracketed) = authority.strip_prefix('[') {
        let Some(end) = bracketed.find(']') else {
            return false;
        };
        if end == 0 {
            return false;
        }
        let suffix = &bracketed[end + 1..];
        return suffix.is_empty()
            || match suffix.strip_prefix(':') {
                Some(port) => !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()),
                None => false,
            };
    }
    if authority.matches(':').count() > 1 {
        return false;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    !host.is_empty()
        && port.map_or(true, |port| {
            !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit())
        })
}

pub(crate) fn current_time() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
