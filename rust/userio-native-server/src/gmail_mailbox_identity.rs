//! Maintained pinned TOML parser, selected account metadata only. This
//! private source uses the exact protected same-open witness and does not
//! retain raw config, credentials, other aliases or launch a process.
use super::super::{CustodyError, Identity};
use super::{validate, GmailMailboxConfigCustody, MAX_TOML_BYTES, PARTS};
use serde::{
    de::{DeserializeSeed, IgnoredAny, MapAccess, Visitor},
    Deserialize, Deserializer,
};
use std::{
    fmt,
    fs::File,
    io::Read,
    os::fd::{AsRawFd, FromRawFd},
};
use userio_core::native_himalaya_sender::canonical_sender_address;

pub(in super::super) struct MailboxIdentity {
    address: String,
    plain_identity_matches: bool,
}

impl MailboxIdentity {
    pub(in super::super) fn matches_expected(&self, expected: &str) -> bool {
        self.plain_identity_matches && self.address == expected
    }
}

#[derive(Deserialize)]
struct SelectedAccount {
    email: Option<String>,
    imap: Option<ImapFields>,
    mailbox: Option<MailboxAliases>,
}
#[derive(Deserialize)]
struct ImapFields {
    sasl: Option<SaslFields>,
}
struct SaslFields {
    plain: Option<PlainFields>,
    other_present: bool,
}
impl<'de> Deserialize<'de> for SaslFields {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct SaslVisitor;
        impl<'de> Visitor<'de> for SaslVisitor {
            type Value = SaslFields;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("SASL mechanism table")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut plain = None;
                let mut other_present = false;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "plain" {
                        if plain.is_some() {
                            return Err(serde::de::Error::custom("duplicate PLAIN mechanism"));
                        }
                        plain = Some(map.next_value::<PlainFields>()?);
                    } else {
                        // Other mechanism contents are not read or retained
                        // as typed fields. They cannot prove PLAIN identity.
                        map.next_value::<IgnoredAny>()?;
                        other_present = true;
                    }
                }
                Ok(SaslFields {
                    plain,
                    other_present,
                })
            }
        }
        d.deserialize_map(SaslVisitor)
    }
}
#[derive(Deserialize)]
struct PlainFields {
    username: Option<String>,
    authcid: Option<String>,
    authzid: Option<String>,
}

// Pinned Himalaya 2.0.0 PLAIN accepts username as authcid's serde alias,
// shell-expands authcid, and passes optional authorization identity through.
// The ordinary legacy Gmail enrollment writes exactly plain.username=email.
// No unsupported mechanism or expansion proves this expected identity.
fn pinned_plain_matches(sasl: Option<&SaslFields>, expected: &str) -> bool {
    let Some(sasl) = sasl else { return false };
    if sasl.other_present {
        return false;
    }
    let Some(plain) = &sasl.plain else {
        return false;
    };
    let authcid = match (plain.username.as_deref(), plain.authcid.as_deref()) {
        (Some(named), None) | (None, Some(named)) => named,
        _ => return false,
    };
    if authcid != expected || authcid.contains('$') || authcid.starts_with('~') {
        return false;
    }
    plain
        .authzid
        .as_deref()
        .is_none_or(|identity| identity.is_empty() || identity == expected)
}

// Only retain whether all case-folded Inbox targets in this one scope are
// equivalent to the literal IMAP INBOX. Pinned Himalaya collects aliases
// into a HashMap after lowercasing keys: conflicting case variants have no
// dependable winner, so refuse them when that scope is effective.
#[derive(Default)]
struct InboxAlias(Option<bool>);

impl<'de> Deserialize<'de> for InboxAlias {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct InboxVisitor;
        impl<'de> Visitor<'de> for InboxVisitor {
            type Value = InboxAlias;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("mailbox alias table")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut inbox = None;
                while let Some(key) = map.next_key::<String>()? {
                    // Same exact lowercase-key semantics as pinned v2.0.0.
                    // TOML map values must be strings; don't retain names.
                    let value = map.next_value::<String>()?;
                    if key.to_lowercase() == "inbox" {
                        let same = value.eq_ignore_ascii_case("INBOX");
                        inbox = Some(inbox.unwrap_or(true) && same);
                    }
                }
                Ok(InboxAlias(inbox))
            }
        }
        d.deserialize_map(InboxVisitor)
    }
}

#[derive(Default, Deserialize)]
struct MailboxAliases {
    #[serde(default, rename = "alias", alias = "aliases")]
    aliases: InboxAlias,
}

struct SelectedConfig {
    account: SelectedAccount,
    global_inbox: Option<bool>,
}

struct Accounts<'a>(&'a str);
impl<'de> DeserializeSeed<'de> for Accounts<'_> {
    type Value = Option<SelectedAccount>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_map(self)
    }
}
impl<'de> Visitor<'de> for Accounts<'_> {
    type Value = Option<SelectedAccount>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("accounts table")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut selected = None;
        while let Some(alias) = map.next_key::<String>()? {
            if alias == self.0 {
                if selected.is_some() {
                    return Err(serde::de::Error::custom("duplicate selected account"));
                }
                selected = Some(map.next_value::<SelectedAccount>()?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(selected)
    }
}
struct Root<'a>(&'a str);
impl<'de> DeserializeSeed<'de> for Root<'_> {
    type Value = Option<SelectedConfig>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_map(self)
    }
}
impl<'de> Visitor<'de> for Root<'_> {
    type Value = Option<SelectedConfig>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("mail configuration table")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut selected = None;
        let mut global_mailbox = None;
        while let Some(key) = map.next_key::<String>()? {
            if key == "accounts" {
                selected = map.next_value_seed(Accounts(self.0))?;
            } else if key == "mailbox" {
                if global_mailbox.is_some() {
                    return Err(serde::de::Error::custom("duplicate mailbox table"));
                }
                global_mailbox = Some(map.next_value::<MailboxAliases>()?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(selected.map(|account| SelectedConfig {
            account,
            global_inbox: global_mailbox.and_then(|m| m.aliases.0),
        }))
    }
}
fn selected_mailbox(bytes: &[u8], alias: &str) -> Result<MailboxIdentity, CustodyError> {
    let raw = std::str::from_utf8(bytes).map_err(|_| CustodyError::InvalidManifest)?;
    let parser = toml::de::Deserializer::parse(raw).map_err(|_| CustodyError::InvalidManifest)?;
    let selected = Root(alias)
        .deserialize(parser)
        .map_err(|_| CustodyError::InvalidManifest)?
        .ok_or(CustodyError::InvalidManifest)?;
    let account = selected.account;
    // Pinned v2 raw IMAP search/fetch use the literal Inbox, while shared
    // message read resolves that name through the account-over-global
    // casefolded alias map. Reject a different effective target, including
    // ambiguous conflicting case spellings in the winning scope. This is
    // only source validation, never proof the child consumed this file.
    let effective_inbox = account
        .mailbox
        .and_then(|m| m.aliases.0)
        .or(selected.global_inbox);
    if effective_inbox == Some(false) {
        return Err(CustodyError::InvalidManifest);
    }
    // Existing legacy chooses email, then imap.sasl.plain.username, then
    // empty. A whitespace-only email is truthy in Python before strip.
    let sasl = account.imap.as_ref().and_then(|imap| imap.sasl.as_ref());
    let address = account
        .email
        .as_deref()
        .filter(|value| !value.is_empty())
        .or_else(|| sasl?.plain.as_ref()?.username.as_deref())
        .ok_or(CustodyError::InvalidManifest)?;
    let trimmed =
        address.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'));
    // Existing canonical address parser is a proven conservative subset
    // of parseaddr, and legacy requires exact original addr-spec equality.
    if canonical_sender_address(trimmed)
        .map_err(|_| CustodyError::InvalidManifest)?
        .as_deref()
        != Some(trimmed)
    {
        return Err(CustodyError::InvalidManifest);
    }
    Ok(MailboxIdentity {
        address: trimmed.to_owned(),
        // Keep legacy lexical observation separate from the pinned PLAIN
        // identity proof; never retain the actual authcid/authzid/password.
        plain_identity_matches: pinned_plain_matches(sasl, trimmed),
    })
}
impl GmailMailboxConfigCustody {
    pub(in super::super) fn read_selected_mailbox(&self) -> Result<MailboxIdentity, CustodyError> {
        self.recheck()?;
        let flags =
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY;
        // SAFETY: retained protected parent directory and fixed leaf, no create.
        let fd = unsafe { libc::openat(self.descriptors[4].as_raw_fd(), PARTS[4].as_ptr(), flags) };
        if fd < 0 {
            return Err(CustodyError::Unavailable);
        }
        // SAFETY: checked newly-owned descriptor.
        let mut file = unsafe { File::from_raw_fd(fd) };
        let check = |file: &File| -> Result<(), CustodyError> {
            let meta = file.metadata().map_err(|_| CustodyError::Unavailable)?;
            validate(&meta, 5, self.owner)?;
            if Identity::from(&meta) != self.identities[5] {
                return Err(CustodyError::Changed);
            }
            Ok(())
        };
        check(&file)?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_TOML_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| CustodyError::Unavailable)?;
        check(&file)?;
        self.recheck()?;
        if bytes.len() as u64 != self.identities[5].size {
            return Err(CustodyError::Changed);
        }
        let selected = selected_mailbox(&bytes, self.selected_alias.as_str());
        bytes.fill(0);
        let selected = selected?;
        check(&file)?;
        self.recheck()?;
        Ok(selected)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_inbox_alias_must_resolve_to_same_raw_imap_folder() {
        let ordinary = "[accounts.fixture]\nemail='fixture@example.invalid'\nimap.sasl.plain.username='fixture@example.invalid'\n";
        // Pinned Himalaya raw IMAP search/fetch select the literal name,
        // shared message read resolves it through the merged casefolded map.
        for (global, selected, accepted) in [
            ("", "", true),
            ("[mailbox.alias]\nInBoX='inbox'\n", "", true),
            ("[mailbox.alias]\nInbox='Archive'\n", "", false),
            (
                "[mailbox.alias]\nInbox='Archive'\n",
                "[accounts.fixture.mailbox.alias]\nINBOX='INBOX'\n",
                true,
            ),
            (
                "[mailbox.alias]\nInbox='INBOX'\n",
                "[accounts.fixture.mailbox.alias]\ninbox='Archive'\n",
                false,
            ),
            ("[mailbox.aliases]\nInbox='INBOX'\n", "", true),
            (
                "",
                "[accounts.fixture.mailbox.alias]\nInbox='INBOX'\ninbox='Archive'\n",
                false,
            ),
            (
                "[mailbox.alias]\nInbox='Archive'\ninbox='Other'\n",
                "[accounts.fixture.mailbox.alias]\nINBOX='INBOX'\n",
                true,
            ),
            (
                "",
                "[accounts.fixture.mailbox.alias]\nInbox='INBOX'\ninbox='inbox'\n",
                true,
            ),
            (
                "[mailbox.alias]\nsent='Somewhere'\n",
                "[accounts.other.mailbox.alias]\ninbox='Archive'\n",
                true,
            ),
            (
                "",
                "[accounts.fixture.mailbox.alias]\nInbox=' INBOX '\n",
                false,
            ),
            (
                "",
                "[accounts.fixture.mailbox.alias]\ninbox=['INBOX']\n",
                false,
            ),
            (
                "[mailbox.alias]\ninbox='INBOX'\n[mailbox.aliases]\ninbox='Archive'\n",
                "",
                false,
            ),
        ] {
            let config = format!("{global}{ordinary}{selected}");
            let result = selected_mailbox(config.as_bytes(), "fixture");
            assert_eq!(
                result.is_ok(),
                accepted,
                "fictional global={global:?} selected={selected:?}"
            );
            if let Ok(identity) = result {
                assert!(identity.matches_expected("fixture@example.invalid"));
            }
        }
    }

    #[test]
    fn pinned_plain_identity_must_match_expected_without_expansion_or_delegation() {
        let baseline = "[accounts.fixture]\nemail='fixture@example.invalid'\n";
        for (fields, bindable) in [
            ("imap.sasl.plain.username='fixture@example.invalid'\n", true),
            ("imap.sasl.plain.authcid='fixture@example.invalid'\n", true),
            ("imap.sasl.plain.username='other@example.invalid'\n", false),
            ("imap.sasl.plain.authcid='Fixture@example.invalid'\n", false),
            ("imap.sasl.plain.authcid='fixture@example.invalid'\nimap.sasl.plain.authzid=''\n", true),
            ("imap.sasl.plain.authcid='fixture@example.invalid'\nimap.sasl.plain.authzid='fixture@example.invalid'\n", true),
            ("imap.sasl.plain.authcid='fixture@example.invalid'\nimap.sasl.plain.authzid='other@example.invalid'\n", false),
            ("imap.sasl.plain.username='fixture@example.invalid'\nimap.sasl.plain.authcid='fixture@example.invalid'\n", false),
            ("imap.sasl.plain.authcid=' fixture@example.invalid '\n", false),
            ("imap.sasl.login.username='fixture@example.invalid'\n", false),
            ("imap.sasl.plain.authcid='fixture@example.invalid'\nimap.sasl.login.username='fixture@example.invalid'\n", false),
            ("", false),
        ] {
            let config = format!("{baseline}{fields}");
            let identity = selected_mailbox(config.as_bytes(), "fixture").ok().unwrap();
            assert_eq!(identity.address, "fixture@example.invalid");
            assert_eq!(identity.matches_expected("fixture@example.invalid"), bindable, "{fields}");
            assert!(!identity.matches_expected("other@example.invalid"));
        }
        for address in ["$FIXTURE@example.invalid", "~fixture@example.invalid"] {
            let config = format!(
                "[accounts.fixture]\nemail='{address}'\nimap.sasl.plain.authcid='{address}'\n"
            );
            let identity = selected_mailbox(config.as_bytes(), "fixture").ok().unwrap();
            assert!(!identity.matches_expected(address));
        }
        assert!(selected_mailbox(
            b"[accounts.fixture]\nemail='fixture@example.invalid'\nimap.sasl.plain.authcid=1",
            "fixture"
        )
        .is_err());
        let generated = br#"[accounts.fixture]
imap.server = "imaps://fixture.invalid:993"
imap.sasl.plain.username = "fixture@example.invalid"
imap.sasl.plain.password.command = ["fixture-helper", "fixture"]
mailbox.alias.inbox = "INBOX"
"#;
        assert!(selected_mailbox(generated, "fixture")
            .ok()
            .unwrap()
            .matches_expected("fixture@example.invalid"));
    }

    #[test]
    fn selected_alias_exact_precedence_and_no_other_config_materialization() {
        let bytes = br#"[accounts.fixture]
email=" fixture@example.invalid "
[accounts.fixture.imap.sasl.plain]
username="fallback@example.invalid"
password="fictional"
[accounts.other]
email="other@example.invalid"
"#;
        assert_eq!(
            selected_mailbox(bytes, "fixture").ok().unwrap().address,
            "fixture@example.invalid"
        );
        let identity = selected_mailbox(bytes, "fixture").ok().unwrap();
        // The legacy email projection still wins, but the pinned child
        // would authenticate another identity, so neither exact binding passes.
        assert!(!identity.matches_expected("fixture@example.invalid"));
        assert!(!identity.matches_expected("other@example.invalid"));
        let fallback = br#"[accounts.fixture.imap.sasl.plain]
username="fallback@example.invalid"
password="fictional"
"#;
        assert_eq!(
            selected_mailbox(fallback, "fixture").ok().unwrap().address,
            "fallback@example.invalid"
        );
        assert!(selected_mailbox(fallback, "fixture")
            .ok()
            .unwrap()
            .matches_expected("fallback@example.invalid"));
        assert!(selected_mailbox(bytes, "missing").is_err());
        assert!(selected_mailbox(
            b"[accounts.fixture]\nemail=' display <x@example.invalid>'",
            "fixture"
        )
        .is_err());
        assert!(selected_mailbox(b"[accounts.fixture]\nemail=' '", "fixture").is_err());
    }
}
