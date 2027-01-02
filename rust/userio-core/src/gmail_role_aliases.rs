//! Exact supported legacy Gmail account-list lexical contract. This is not
//! file custody, registered account proof, mailbox identity or authorization.
#[derive(Clone, Eq, PartialEq)]
pub struct GmailAlias(String);
impl GmailAlias {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn source(&self) -> String {
        if self.0 == "gmail" {
            "gmail".into()
        } else {
            format!("gmail:{}", self.0)
        }
    }
}
pub struct GmailAliases(Vec<GmailAlias>);
impl GmailAliases {
    pub fn ordered(&self) -> &[GmailAlias] {
        &self.0
    }
}
fn trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}
fn splitline(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r'
            | '\u{b}'
            | '\u{c}'
            | '\u{1c}'
            | '\u{1d}'
            | '\u{1e}'
            | '\u{85}'
            | '\u{2028}'
            | '\u{2029}'
    )
}
fn valid_alias(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

/// Exact named-account selection for pinned Himalaya 2.0.0. Its
/// pimalaya-config 0.1.1 TomlConfig::take_account(Some("default")) selects
/// the marked default account rather than the literal alias. Keep the
/// lexical list parser unchanged; refuse only that reserved child selector
/// at actual named-account binding boundaries.
pub fn is_literal_named_himalaya_alias(value: &str) -> bool {
    valid_alias(value) && value != "default"
}

pub fn parse_alias_file(bytes: &[u8]) -> Result<GmailAliases, ()> {
    if bytes.len() > 64 * 1024 {
        return Err(());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ())?;
    let mut aliases = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in text.split(splitline) {
        let line = trim(line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !valid_alias(line) || !seen.insert(line) {
            return Err(());
        }
        aliases.push(GmailAlias(line.to_owned()));
        if aliases.len() > 256 {
            return Err(());
        }
    }
    Ok(GmailAliases(aliases))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_order_and_source_labels_with_duplicate_refusal() {
        let a = parse_alias_file(b" # comment\r\n other-1 \n gmail\n\t# comment\nA_2\n")
            .ok()
            .unwrap();
        assert_eq!(
            a.ordered()
                .iter()
                .map(GmailAlias::source)
                .collect::<Vec<_>>(),
            ["gmail:other-1", "gmail", "gmail:A_2"]
        );
        for bad in [
            b"gmail\ngmail".as_slice(),
            b"bad alias",
            b"-bad",
            b"gmail # comment",
            b"\xff",
        ] {
            assert!(parse_alias_file(bad).is_err());
        }
        assert!(parse_alias_file(b"").ok().unwrap().ordered().is_empty());
    }
}
