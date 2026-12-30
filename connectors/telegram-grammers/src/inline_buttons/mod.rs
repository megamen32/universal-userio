//! Interactive messages are dispatched by the existing verified Telegram
//! account actor. The helper supplies one private inline result and owns taps.
mod bot;
mod journal;
mod native;
#[cfg(test)]
mod tests;

use grammers_session::Session;
use grammers_tl_types::enums as e;
use opentele2_grammers::client::Invoker;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

pub(crate) const OPERATION: &str = "message.buttons";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Button {
    id: String,
    text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Intent {
    text: String,
    buttons: Vec<Button>,
}

fn string(value: &Value, max: usize) -> Result<&str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= max && !s.contains('\0'))
        .ok_or("invalid_request")
}

impl Intent {
    fn parse(value: &Value) -> Result<Self> {
        let text = string(&value["text"], 4096)?.into();
        let items = value["buttons"]
            .as_array()
            .filter(|v| (1..=8).contains(&v.len()))
            .ok_or("invalid_request")?;
        let mut buttons: Vec<Button> = Vec::new();
        for item in items {
            if item.as_object().map(|o| o.len()) != Some(2) {
                return Err("invalid_request");
            }
            let id = string(&item["id"], 64)?;
            if buttons.iter().any(|b| b.id == id) {
                return Err("invalid_request");
            }
            buttons.push(Button {
                id: id.into(),
                text: string(&item["text"], 64)?.into(),
            });
        }
        Ok(Self { text, buttons })
    }

    fn payload(&self) -> Value {
        json!({"text":self.text,"buttons":self.buttons.iter().map(|b| json!({"id":b.id,"text":b.text})).collect::<Vec<_>>()})
    }
}

pub struct Binding {
    chat: String,
    peer: String,
    token: PathBuf,
    journal: PathBuf,
}

impl Binding {
    pub(crate) fn load(account: &str) -> Option<Self> {
        if std::env::var("USERIO_TELEGRAM_INLINE_ACCOUNT_REF")
            .ok()?
            .as_str()
            != account
        {
            return None;
        }
        let chat = std::env::var("USERIO_TELEGRAM_INLINE_CHAT_ID").ok()?;
        let peer = std::env::var("USERIO_TELEGRAM_INLINE_PEER_ID").ok()?;
        let token = PathBuf::from(std::env::var_os("USERIO_TELEGRAM_INLINE_TOKEN_FILE")?);
        let journal = PathBuf::from(std::env::var_os("USERIO_CONNECTOR_REACT_JOURNAL_DIR")?)
            .join("inline-buttons.sqlite");
        if chat.is_empty() || peer.parse::<i64>().ok()? == 0 {
            return None;
        }
        Some(Self {
            chat,
            peer,
            token,
            journal,
        })
    }
}

async fn open_bot(path: PathBuf) -> Result<bot::Bot> {
    tokio::task::spawn_blocking(move || bot::Bot::open(&path))
        .await
        .map_err(|_| "unavailable")?
}

fn receipt(id: &str, chat: &str, peer: &str, request: &journal::Request, message: i32) -> Value {
    json!({"status":"sent","request_id":id,"chat_id":chat,"peer_ref":peer,"message_ref":message.to_string(),
           "via_bot_ref":request.bot_id.to_string()})
}

pub(crate) async fn execute<I: Invoker, S: Session>(
    invoker: &I,
    session: &S,
    library: Option<&grammers_client::Client>,
    actor: i64,
    config: &crate::store::Config,
    binding: Binding,
    id: &str,
    input: &Value,
) -> Result<Value> {
    let chat = string(&input["chat_id"], 512)?;
    if chat != binding.chat || config.account != format!("telegram:{actor}") {
        return Err("forbidden");
    }
    let reference = config
        .scoped_conversation(chat)
        .map_err(|_| "unavailable")?
        .ok_or("forbidden")?;
    if reference.peer_id != binding.peer {
        return Err("forbidden");
    }
    let mode = input["mode"].as_str().ok_or("invalid_request")?;
    let scope = json!([config.user, config.account, chat, binding.peer]).to_string();
    let journal = journal::Journal::open(&binding.journal, &scope)?;

    if mode == "poll" {
        let after = input["cursor"]
            .as_i64()
            .filter(|n| *n >= 0)
            .ok_or("invalid_request")?;
        let bot = open_bot(binding.token).await;
        let mut result = tokio::task::spawn_blocking(move || {
            // Acknowledge only what has already committed. The returned next
            // provider batch is not confirmed, and is read on a later poll.
            let provider = bot.and_then(|bot| {
                bot.pump(&journal, None, 0, None)
                    .and_then(|offset| offset.map_or(Ok(false), |n| bot.advance(n)))
            });
            let mut events = journal.events(after)?;
            match provider {
                Ok(pending) => events["provider_pending"] = json!(pending),
                Err(_) if events["events"] == json!([]) => return Err("unavailable"),
                Err(_) => events["provider_pending"] = Value::Null,
            }
            Ok(events)
        })
        .await
        .map_err(|_| "unavailable")??;
        result["chat_id"] = json!(chat);
        return Ok(result);
    }

    if !matches!(mode, "send" | "status") {
        return Err("invalid_request");
    }
    if id.trim().is_empty() || id.len() > 160 || id.contains('\0') {
        return Err("invalid_request");
    }
    let send_intent = if mode == "send" {
        Some(Intent::parse(input)?)
    } else {
        None
    };
    let prior = journal.find(id)?;
    if let Some(request) = &prior {
        if send_intent
            .as_ref()
            .is_some_and(|intent| request.intent != *intent)
        {
            return Err("invalid_request");
        }
        if let Some(message) = request.message {
            return Ok(receipt(id, chat, &binding.peer, request, message));
        }
    }
    if mode == "status" && !prior.as_ref().is_some_and(|r| r.attempted) {
        return Ok(json!({"status":"not_sent","request_id":id,"chat_id":chat}));
    }

    let self_chat = binding.peer.parse::<i64>().ok() == Some(actor);
    let peer = if self_chat {
        e::InputPeer::PeerSelf
    } else {
        let peer: e::InputPeer = tokio::time::timeout(
            Duration::from_secs(5),
            crate::lifecycle::send_peer(library, invoker, session, &reference),
        )
        .await
        .map_err(|_| "unavailable")?
        .map_err(|_| "unavailable")?
        .into();
        // Channels can publish under a channel identity: do not claim a normal
        // account sender on that path. Initial opt-in supports DMs/basic groups.
        if !matches!(peer, e::InputPeer::User(_) | e::InputPeer::Chat(_)) {
            return Err("forbidden");
        }
        peer
    };

    let request = match prior {
        Some(request) if request.attempted => request,
        _ => {
            let bot = open_bot(binding.token).await?;
            let bot_user = native::resolve_bot(invoker, &bot).await?;
            let mut request =
                journal.prepare(id, send_intent.as_ref().ok_or("invalid_request")?, bot.id)?;
            let query = native::query(
                invoker,
                peer.clone(),
                bot_user,
                actor,
                bot,
                &binding.journal,
                &scope,
                &request,
            )
            .await?;
            journal.begin(id)?;
            // An unacknowledged send is looked up immediately by its unique
            // keyboard fingerprint. A subsequent call can only read it back.
            match native::send(invoker, peer.clone(), query, &request).await {
                native::Submission::Locator(message) => {
                    let _ = journal.locate(id, message);
                    request.locator = Some(message);
                }
                native::Submission::Refused => {
                    journal.release(id).map_err(|_| "unknown")?;
                    return Err("forbidden");
                }
                native::Submission::NeedsReadback => {}
            }
            request
        }
    };
    let Some(message) = native::readback(invoker, peer, &binding.peer, actor, &request).await
    else {
        return Err("unknown");
    };
    journal.confirm(id, message).map_err(|_| "unknown")?;
    Ok(receipt(id, chat, &binding.peer, &request, message))
}
