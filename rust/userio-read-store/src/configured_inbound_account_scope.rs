//! Selected provider account identity and row-key validation.
/// Private provider modules pass their retained, rechecked account row.
/// This is not a provider credential, selected writer or grant.
#[derive(Clone, Copy)]
pub(in super::super) enum SelectedIngressAccount<'a> {
    Max {
        account_ref: &'a str,
        credential_ref: &'a str,
        peer_id: &'a str,
    },
    Gmail {
        account_ref: &'a str,
        credential_ref: &'a str,
    },
    Matrix {
        account_ref: &'a str,
        credential_ref: &'a str,
        own_user: &'a str,
    },
    Sms,
    Vk {
        account_ref: &'a str,
        credential_ref: &'a str,
        peer_id: &'a str,
    },
    Yandex {
        account_ref: &'a str,
        credential_ref: &'a str,
        peer_id: &'a str,
        own_guid: &'a str,
    },
}
impl SelectedIngressAccount<'_> {
    pub(super) fn account_ref(&self) -> &str {
        match self {
            Self::Max { account_ref, .. }
            | Self::Gmail { account_ref, .. }
            | Self::Matrix { account_ref, .. }
            | Self::Vk { account_ref, .. }
            | Self::Yandex { account_ref, .. } => account_ref,
            Self::Sms => "sms",
        }
    }
    pub(super) fn credential_ref(&self) -> &str {
        match self {
            Self::Max { credential_ref, .. }
            | Self::Gmail { credential_ref, .. }
            | Self::Matrix { credential_ref, .. }
            | Self::Vk { credential_ref, .. }
            | Self::Yandex { credential_ref, .. } => credential_ref,
            Self::Sms => "sms-native:default",
        }
    }
    pub(super) fn provider(&self) -> &str {
        match self {
            Self::Max { .. } => "max",
            Self::Gmail { .. } => "email",
            Self::Matrix { .. } => "matrix",
            Self::Sms => "sms",
            Self::Vk { .. } => "vk",
            Self::Yandex { .. } => "yandex",
        }
    }
    pub(super) fn source(&self) -> &str {
        match self {
            Self::Max { .. } => "max",
            Self::Sms => "sms",
            Self::Vk { .. } => "vk",
            Self::Yandex { .. } => "yandex",
            Self::Gmail { account_ref, .. } | Self::Matrix { account_ref, .. } => account_ref,
        }
    }
    pub(super) fn valid_key(&self, peer: &str, id: &str) -> bool {
        match self {
            Self::Yandex {
                account_ref,
                peer_id,
                own_guid,
                ..
            } => {
                account_ref
                    .strip_prefix("yandex:")
                    .is_some_and(canonical_positive)
                    && peer == *peer_id
                    && yandex_identity(peer)
                    && yandex_identity(own_guid)
                    && id
                        .strip_prefix(&format!("{account_ref}|{peer}:"))
                        .is_some_and(canonical_positive)
            }
            Self::Vk {
                account_ref,
                peer_id,
                ..
            } => {
                account_ref
                    .strip_prefix("vk:")
                    .is_some_and(canonical_positive)
                    && peer == *peer_id
                    && vk_peer(peer)
                    && id
                        .strip_prefix(&format!("{account_ref}|{peer}:"))
                        .is_some_and(canonical_positive)
            }
            Self::Sms => {
                !peer.is_empty()
                    && peer.len() <= 1024
                    && !peer.chars().any(char::is_control)
                    && id
                        .strip_prefix("sms-native:")
                        .is_some_and(canonical_positive)
            }
            Self::Max {
                account_ref,
                peer_id,
                ..
            } => {
                let account_valid = account_ref
                    .strip_prefix("max:")
                    .is_some_and(|s| canonical_positive(s));
                let prefix = format!("{account_ref}|{peer_id}:");
                account_valid
                    && canonical_peer(peer_id)
                    && peer == *peer_id
                    && id.strip_prefix(&prefix).is_some_and(canonical_positive)
            }
            Self::Matrix {
                account_ref,
                own_user,
                ..
            } => {
                let valid = account_ref.strip_prefix("matrix:").is_some_and(|v| {
                    v.len() == 28
                        && v.bytes()
                            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                });
                valid
                    && canonical_matrix_user(own_user)
                    && canonical_matrix_room(peer)
                    && id
                        .strip_prefix(&format!("{peer}:"))
                        .is_some_and(|event| matrix_lexeme(event, '$'))
            }
            Self::Gmail { account_ref, .. } => {
                let valid = account_ref.strip_prefix("email:").is_some_and(|v| {
                    v.len() == 28
                        && v.bytes()
                            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                });
                let prefix = format!("{account_ref}:");
                valid
                    && !peer.is_empty()
                    && id
                        .strip_prefix(&prefix)
                        .and_then(|v| v.split_once(':'))
                        .is_some_and(|(validity, uid)| {
                            canonical_positive(validity) && canonical_positive(uid)
                        })
            }
        }
    }
}
pub(super) fn vk_peer(raw: &str) -> bool {
    raw.parse::<i64>()
        .is_ok_and(|v| v != 0 && v.to_string() == raw)
}
fn canonical_positive(raw: &str) -> bool {
    raw.parse::<u64>()
        .is_ok_and(|v| v > 0 && v.to_string() == raw)
}
pub(super) fn canonical_peer(raw: &str) -> bool {
    raw.parse::<i64>().is_ok_and(|v| v.to_string() == raw)
}

fn matrix_lexeme(raw: &str, prefix: char) -> bool {
    raw.len() > 1
        && raw.len() <= 1024
        && raw.starts_with(prefix)
        && !raw.chars().any(|c| c.is_control() || c.is_whitespace())
}
pub(super) fn canonical_matrix_room(raw: &str) -> bool {
    matrix_lexeme(raw, '!')
}
pub(super) fn canonical_matrix_user(raw: &str) -> bool {
    matrix_lexeme(raw, '@')
        && raw
            .split_once(':')
            .is_some_and(|(local, server)| local.len() > 1 && !server.is_empty())
}

pub(in super::super) fn yandex_identity(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 200
        && value.bytes().all(|b| b.is_ascii_graphic() && b != b'|')
}
