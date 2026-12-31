//! Credential-free existing self-service onboarding link. The actual
//! admitted username and read gate are supplied by primary MCP; this does not
//! open a provider, issue auth credentials, begin QR, or mutate an account.
use serde_json::{json, Value};
use std::fmt::Write;

const PUBLIC_WEB_URL: &str = "https://msg.bezrabotnyi.com";
const INSTRUCTIONS:&str="Откройте ссылку и войдите в тот же профиль UserIO, который указан в userio_username. Подключение завершите на странице.";
const TELEGRAM:&str=" Нажмите «Показать QR-код» или «Переподключить Telegram». QR-код обновляется автоматически; ссылка остаётся прежней. Отсканируйте его в Telegram: Настройки → Устройства → Подключить устройство. Код входа и облачный пароль вводите только на странице. Для восстановления выберите тот же Telegram-аккаунт.";

fn encode_next(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else if byte == b' ' {
            encoded.push('+');
        } else {
            write!(&mut encoded, "%{byte:02X}").expect("String formatting");
        }
    }
    encoded
}

pub(crate) fn account_add_link(arguments: &Value, username: &str) -> Result<Value, ()> {
    if username.is_empty() {
        return Err(());
    }
    let fields = arguments.as_object().ok_or(())?;
    if fields.keys().any(|key| key != "provider") {
        return Err(());
    }
    let provider = match fields.get("provider") {
        None => None,
        Some(v) => Some(match v.as_str().ok_or(())? {
            "vk" => "vk-personal",
            "mail" | "email" => "imap",
            "phone" => "calls",
            p @ ("telegram" | "whatsapp" | "max" | "vk-personal" | "vk-community" | "gmail"
            | "yandex" | "imap" | "matrix" | "sms" | "calls" | "dion" | "chatgpt") => p,
            _ => return Err(()),
        }),
    };
    let path = match provider {
        Some("telegram") => "/telegram-qr/".to_owned(),
        Some("chatgpt") => "/connect-mcp".to_owned(),
        Some(p) => format!("/accounts/connect/new?service={p}"),
        None => "/accounts/connect/new".to_owned(),
    };
    let instructions = if provider == Some("telegram") {
        format!("{INSTRUCTIONS}{TELEGRAM}")
    } else {
        INSTRUCTIONS.to_owned()
    };
    Ok(
        json!({"ok":true,"status":"awaiting_user","provider":provider,"userio_username":username,
        "login_url":format!("{PUBLIC_WEB_URL}/login?next={}",encode_next(&path)),
        "connect_url":format!("{PUBLIC_WEB_URL}{path}"),"instructions":instructions,"next_tool":"userio.accounts.list"}),
    )
}
