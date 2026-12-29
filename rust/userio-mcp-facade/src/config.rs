//! Trusted operator configuration. Pure parsing, no I/O.
//!
//! ```json
//! {"timeout_ms":5000,"connectors":[{"account_ref":"a","url":"http://127.0.0.1:8080",
//!   "token_file":"/run/secrets/token","allow":["channels.read","reply"]}]}
//! ```
//! `allow` is the operator's grant for that exact account; a connector that
//! advertises more gets no more. Connector URLs never come from MCP clients.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub account_ref: String,
    pub url: String,
    pub token_file: String,
    pub allow: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub timeout_ms: u64,
    pub connectors: Vec<Binding>,
}

const DEFAULT_TIMEOUT_MS: u64 = 10_000;

fn text(v: &Value, key: &str) -> Result<String, String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("connector field `{key}` must be a non-empty string"))
}

fn binding(v: &Value) -> Result<Binding, String> {
    let url = text(v, "url")?;
    if !(url.starts_with("http://") || url.starts_with("https://")) || url.contains('@') {
        return Err("connector url must be http(s) without credentials".into());
    }
    let allow = v
        .get("allow")
        .and_then(Value::as_array)
        .ok_or("connector field `allow` must list the granted operations")?
        .iter()
        .map(|o| o.as_str().map(str::to_string).ok_or("`allow` holds operation names"))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Binding {
        account_ref: text(v, "account_ref")?,
        url: url.trim_end_matches('/').to_string(),
        token_file: text(v, "token_file")?,
        allow,
    })
}

pub fn parse(raw: &str) -> Result<Config, String> {
    let v: Value = serde_json::from_str(raw).map_err(|e| format!("config is not JSON: {e}"))?;
    let connectors = v
        .get("connectors")
        .and_then(Value::as_array)
        .ok_or("config needs a `connectors` array")?
        .iter()
        .map(binding)
        .collect::<Result<Vec<_>, _>>()?;
    let timeout_ms = match v.get("timeout_ms") {
        None => DEFAULT_TIMEOUT_MS,
        Some(t) => t.as_u64().filter(|t| *t > 0).ok_or("`timeout_ms` must be positive")?,
    };
    Ok(Config { timeout_ms, connectors })
}

impl Config {
    /// Distinct accounts in configuration order.
    pub fn accounts(&self) -> Vec<&str> {
        self.connectors.iter().fold(Vec::<&str>::new(), |mut acc, b| {
            if !acc.contains(&b.account_ref.as_str()) {
                acc.push(b.account_ref.as_str());
            }
            acc
        })
    }

    pub fn bindings_of(&self, account: &str) -> Vec<&Binding> {
        self.connectors.iter().filter(|b| b.account_ref == account).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_refuses() {
        let c = parse(r#"{"connectors":[{"account_ref":"a","url":"http://h:1/","token_file":"t","allow":["x"]}]}"#)
            .unwrap();
        assert_eq!(c.timeout_ms, DEFAULT_TIMEOUT_MS);
        assert_eq!(c.connectors[0].url, "http://h:1");
        assert!(parse(r#"{"connectors":[{"account_ref":"a","url":"http://u:p@h","token_file":"t","allow":[]}]}"#).is_err());
        assert!(parse(r#"{"connectors":[{"account_ref":"a","url":"http://h","token_file":"t"}]}"#).is_err());
    }
}
