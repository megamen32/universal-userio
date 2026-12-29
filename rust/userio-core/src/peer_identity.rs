//! Pure provider/account branching for the persisted conversation key.
//! Lexemes are produced by the versioned caller's Python Unicode operations
//! during migration, so database identities survive the language transition.

/// All four strings have already undergone Python str.strip().
/// sender_folded is sender.casefold(); telegram_numeric_peer is
/// peer_id.lstrip("-").isdigit(). No provider lookup is performed here.
#[derive(Debug, Clone, Copy)]
pub struct PeerLexemes<'a> {
    pub source: &'a str,
    pub account_ref: &'a str,
    pub peer_id: &'a str,
    pub sender: &'a str,
    pub sender_folded: &'a str,
    pub telegram_numeric_peer: bool,
    pub native_sms: bool,
}

pub fn conversation_key(p: PeerLexemes<'_>) -> String {
    let source = p.source;
    let account = p.account_ref;
    let peer = p.peer_id;
    let sender = p.sender;
    match source {
        "yandex" if account.starts_with("yandex:") && !peer.is_empty() => {
            format!("yandex:{account}:{peer}")
        }
        "max" if !account.is_empty() && !peer.is_empty() => format!("max:{account}:{peer}"),
        "vk" if account.starts_with("vk:") && !peer.is_empty() => format!("vk:{account}:{peer}"),
        "dion" if account.starts_with("dion:") && !peer.is_empty() => format!("dion:{account}:{peer}"),
        "sms" if p.native_sms => format!("sms:{sender}"),
        "sms" if account.starts_with("sms:") => {
            let identity = if peer.is_empty() { sender } else { peer };
            format!("sms:{account}:{identity}")
        }
        "sms" => format!("sms:{sender}"),
        "telegram" if p.telegram_numeric_peer && !account.is_empty() => {
            format!("telegram:{account}:{peer}")
        }
        "telegram" => format!("telegram:{sender}"),
        s if s.starts_with("email:") => format!("{s}:{}", p.sender_folded),
        s if s == "email" || s == "gmail" || s.starts_with("gmail:") => {
            format!("email:{}", p.sender_folded)
        }
        s if s.starts_with("matrix:") && !peer.is_empty() => format!("{s}:{peer}"),
        _ => format!("{source}:{sender}"),
    }
}
