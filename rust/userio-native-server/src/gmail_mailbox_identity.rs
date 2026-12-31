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
}

impl MailboxIdentity {
    pub(in super::super) fn matches_expected(&self, expected: &str) -> bool {
        self.address == expected
    }
}

#[derive(Deserialize)]
struct SelectedAccount {
    email: Option<String>,
    imap: Option<ImapFields>,
}
#[derive(Deserialize)]
struct ImapFields {
    sasl: Option<SaslFields>,
}
#[derive(Deserialize)]
struct SaslFields {
    plain: Option<PlainFields>,
}
#[derive(Deserialize)]
struct PlainFields {
    username: Option<String>,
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
    type Value = Option<SelectedAccount>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_map(self)
    }
}
impl<'de> Visitor<'de> for Root<'_> {
    type Value = Option<SelectedAccount>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("mail configuration table")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut selected = None;
        while let Some(key) = map.next_key::<String>()? {
            if key == "accounts" {
                selected = map.next_value_seed(Accounts(self.0))?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(selected)
    }
}
fn selected_mailbox(bytes: &[u8], alias: &str) -> Result<MailboxIdentity, CustodyError> {
    let raw = std::str::from_utf8(bytes).map_err(|_| CustodyError::InvalidManifest)?;
    let parser = toml::de::Deserializer::parse(raw).map_err(|_| CustodyError::InvalidManifest)?;
    let account = Root(alias)
        .deserialize(parser)
        .map_err(|_| CustodyError::InvalidManifest)?
        .ok_or(CustodyError::InvalidManifest)?;
    // Existing legacy chooses email, then imap.sasl.plain.username, then
    // empty. A whitespace-only email is truthy in Python before strip.
    let address = account
        .email
        .filter(|value| !value.is_empty())
        .or_else(|| account.imap?.sasl?.plain?.username)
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
        assert!(identity.matches_expected("fixture@example.invalid"));
        assert!(!identity.matches_expected("other@example.invalid"));
        let fallback = br#"[accounts.fixture.imap.sasl.plain]
username="fallback@example.invalid"
password="fictional"
"#;
        assert_eq!(
            selected_mailbox(fallback, "fixture").ok().unwrap().address,
            "fallback@example.invalid"
        );
        assert!(selected_mailbox(bytes, "missing").is_err());
        assert!(selected_mailbox(
            b"[accounts.fixture]\nemail=' display <x@example.invalid>'",
            "fixture"
        )
        .is_err());
        assert!(selected_mailbox(b"[accounts.fixture]\nemail=' '", "fixture").is_err());
    }
}
