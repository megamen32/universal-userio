//! Pure public-only metadata classification for the existing /v1/accounts.
//! The caller must supply independently verified binding facts for the already
//! admitted owner and exact stored account. This module cannot read, parse or
//! retain a credential reference, decide principal scope, or grant access.
use super::{
    AccountRouteAdmission, DisconnectReason, PublicAccountMetadata, PublicAccountRow, SmsTransport,
};
use crate::AdmittedOwner;

/// Trusted *classification* of the existing account reference, not the
/// reference itself. The future adapter must derive the prefix/exact class
/// from its actual validated account, never from a caller argument.
/// Himalaya supplies only the already verified public alias, not a path or
/// raw credential reference. Its empty alias follows the existing fallback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VerifiedBindingKind<'a> {
    TelegramQrAccount,
    ChatGptSession,
    Himalaya { public_alias: &'a str },
    Connector,
    SmsAgent,
    SmsNativeDefault,
    SmsNativeOther,
    Environment,
    Telemost,
    Other,
}

/// Python re.fullmatch(r"gmail-(.+)", account_id, re.IGNORECASE).
/// Python's Unicode case-insensitive ASCII i includes dotless/dotted I;
/// Python dot matches anything except LF, and the suffix must be nonempty.
fn gmail_id_alias(id: &str) -> Option<&str> {
    let mut chars = id.char_indices();
    for expected in ['g', 'm', 'a', 'i', 'l', '-'] {
        let (_, actual) = chars.next()?;
        let matched = if expected == 'i' {
            matches!(actual, 'i' | 'I' | 'İ' | 'ı')
        } else {
            actual.eq_ignore_ascii_case(&expected)
        };
        if !matched {
            return None;
        }
    }
    let (start, _) = chars.next()?;
    let suffix = &id[start..];
    (!suffix.contains('\n')).then_some(suffix)
}

/// Source independent of a binding fact. Gmail is intentionally excluded.
pub(super) fn source_without_binding(row: &PublicAccountRow) -> Option<String> {
    if row.provider == "gmail" {
        return None;
    }
    if matches!(row.provider.as_str(), "matrix" | "email" | "chatgpt")
        && row.id.starts_with(&format!("{}:", row.provider))
    {
        return Some(row.id.clone());
    }
    Some(row.provider.clone())
}

fn source(row: &PublicAccountRow, binding: VerifiedBindingKind<'_>) -> String {
    if let Some(public) = source_without_binding(row) {
        return public;
    }
    let alias = match binding {
        VerifiedBindingKind::Himalaya { public_alias } if !public_alias.is_empty() => public_alias,
        _ => gmail_id_alias(&row.id).unwrap_or(""),
    };
    if alias.is_empty() || alias == "gmail" {
        "gmail".into()
    } else {
        format!("gmail:{alias}")
    }
}

/// These cases are invariant across every possible existing binding class.
/// Never infer the Other class merely because a binding fact is unavailable.
pub(super) fn disconnect_without_binding(row: &PublicAccountRow) -> Option<DisconnectReason> {
    let provider = row.provider.to_lowercase();
    match provider.as_str() {
        "whatsapp" if row.id.contains(":account-") => Some(DisconnectReason::Allowed),
        "phone" if row.id.starts_with("phone:sip:") => Some(DisconnectReason::Allowed),
        "phone" | "telemost" => Some(DisconnectReason::ServerManaged),
        _ => None,
    }
}

fn disconnect(row: &PublicAccountRow, binding: VerifiedBindingKind<'_>) -> DisconnectReason {
    if let Some(public) = disconnect_without_binding(row) {
        return public;
    }
    // The existing disconnect policy lowercases provider, unlike source and
    // transport (which compare the stored provider exactly).
    let provider = row.provider.to_lowercase();
    use VerifiedBindingKind as Kind;
    match (provider.as_str(), binding) {
        ("telegram", Kind::TelegramQrAccount)
        | ("chatgpt", Kind::ChatGptSession)
        | ("gmail", Kind::Himalaya { .. })
        | ("matrix" | "email" | "vk" | "yandex" | "max" | "dion", Kind::Connector) => {
            DisconnectReason::Allowed
        }
        ("sms", Kind::SmsAgent) => DisconnectReason::SmsAgent,
        ("sms", _) => DisconnectReason::ServerManaged,
        (_, Kind::Environment | Kind::SmsNativeDefault | Kind::SmsNativeOther | Kind::Telemost) => {
            DisconnectReason::ServerManaged
        }
        _ => DisconnectReason::NotConfigured,
    }
}

fn sms_transport(row: &PublicAccountRow, binding: VerifiedBindingKind<'_>) -> Option<SmsTransport> {
    if row.provider != "sms" {
        return None;
    }
    Some(match binding {
        VerifiedBindingKind::SmsNativeDefault => SmsTransport::Native,
        VerifiedBindingKind::SmsAgent => SmsTransport::Apk,
        _ => SmsTransport::Unconfigured,
    })
}

/// The output supplies display metadata only. In particular Allowed is the
/// old UI can_disconnect flag, not authorization to disconnect anything.
pub(crate) fn classify_public_account(
    owner: &AdmittedOwner<'_>,
    row: &PublicAccountRow,
    binding: VerifiedBindingKind<'_>,
) -> PublicAccountMetadata {
    PublicAccountMetadata {
        owner: owner.user_id().into(),
        id: row.id.clone(),
        provider: row.provider.clone(),
        source: source(row, binding),
        disconnect: disconnect(row, binding),
        sms_transport: sms_transport(row, binding),
    }
}

/// Existing account row capabilities filtered by the already verified principal
/// mask. Displaying a capability does not grant it. Legacy accounts() contains
/// only read/reply; download/media can never be manufactured by this projection.
pub(super) fn public_capabilities(
    row: &PublicAccountRow,
    access: &AccountRouteAdmission<'_>,
) -> Vec<&'static str> {
    let mut capabilities = Vec::new();
    if row.can_read && access.read {
        capabilities.push("read");
    }
    if row.can_reply && access.send && !access.read_only {
        capabilities.push("reply");
    }
    if !access.download {
        capabilities.retain(|cap| !matches!(*cap, "download" | "media"));
    }
    capabilities
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn binding(case: &Value) -> VerifiedBindingKind<'_> {
        use VerifiedBindingKind::*;
        match case["binding"].as_str().unwrap() {
            "telegram_qr_account" => TelegramQrAccount,
            "chatgpt_session" => ChatGptSession,
            "himalaya" => Himalaya {
                public_alias: case["alias"].as_str().unwrap(),
            },
            "connector" => Connector,
            "sms_agent" => SmsAgent,
            "sms_native_default" => SmsNativeDefault,
            "sms_native_other" => SmsNativeOther,
            "environment" => Environment,
            "telemost" => Telemost,
            "other" => Other,
            _ => panic!("unknown synthetic binding kind"),
        }
    }

    #[test]
    fn public_account_metadata_and_visibility_match_legacy_reference() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/owner_account_classifier.json"
        ))
        .unwrap();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let cases = cases.as_array().unwrap();
        assert_eq!(cases.len(), 40);
        for case in cases {
            let row = PublicAccountRow {
                id: case["account_id"].as_str().unwrap().into(),
                provider: case["provider"].as_str().unwrap().into(),
                display_name: "synthetic".into(),
                can_read: case["can_read"].as_bool().unwrap(),
                can_reply: case["can_reply"].as_bool().unwrap(),
                enabled: true,
            };
            let access = AccountRouteAdmission {
                owner: &owner,
                read: case["caps"]["read"].as_bool().unwrap(),
                send: case["caps"]["send"].as_bool().unwrap(),
                download: case["caps"]["download"].as_bool().unwrap(),
                read_only: case["read_only"].as_bool().unwrap(),
            };
            let metadata = classify_public_account(&owner, &row, binding(case));
            assert_eq!(metadata.owner, owner.user_id());
            assert_eq!(metadata.id, row.id);
            assert_eq!(metadata.provider, row.provider);
            let reason = metadata.disconnect.text();
            let mut actual = json!({
                "source":metadata.source,
                "can_disconnect":reason.is_empty(),
                "disconnect_reason":reason,
                "capabilities":public_capabilities(&row,&access),
            });
            if let Some(transport) = metadata.sms_transport {
                actual["transport"] = json!(transport.text());
            }
            assert_eq!(actual, case["expected"], "{}", case["id"]);
        }
    }

    #[test]
    fn gmail_alias_fallback_matches_legacy_dot_and_case_rules() {
        assert_eq!(gmail_id_alias("GMAİL-test"), Some("test"));
        assert_eq!(gmail_id_alias("GMAıl-test"), Some("test"));
        assert_eq!(gmail_id_alias("gmail-"), None);
        assert_eq!(gmail_id_alias("gmail-a\nb"), None);
        assert_eq!(gmail_id_alias("gmail-a\rb"), Some("a\rb"));
    }
}
