//! Account-scoped basic group creation. A durable SQLite claim precedes the one mutation.
use crate::store::Config;
use grammers_mtsender::InvocationError;
use grammers_session::{types::PeerId, Session};
use grammers_tl_types::{enums as e, functions as f, types as t};
use opentele2_grammers::client::Invoker;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{collections::HashSet, time::Duration};

type Result<T> = std::result::Result<T, &'static str>;

pub struct GroupCreateError {
    pub(crate) code: &'static str,
    pub(crate) no_effect: bool,
    pub(crate) rpc_error: Option<String>,
}

impl GroupCreateError {
    fn not_submitted(code: &'static str) -> Self {
        Self {
            code,
            no_effect: true,
            rpc_error: None,
        }
    }
}

impl From<&'static str> for GroupCreateError {
    fn from(code: &'static str) -> Self {
        Self {
            code,
            no_effect: matches!(code, "invalid_request" | "not_found" | "forbidden"),
            rpc_error: None,
        }
    }
}

struct Request<'a> {
    title: &'a str,
    participants: Vec<&'a str>,
}

fn numeric(value: &str) -> Option<i64> {
    value
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0 && id.to_string() == value)
}

impl<'a> Request<'a> {
    fn parse(payload: &'a Value) -> Result<Self> {
        let title = payload["title"]
            .as_str()
            .map(str::trim)
            .filter(|title| !title.is_empty() && title.encode_utf16().count() <= 128)
            .ok_or("invalid_request")?;
        let participants = payload["participant_ids"]
            .as_array()
            .filter(|ids| (1..=50).contains(&ids.len()))
            .ok_or("invalid_request")?
            .iter()
            .map(|id| id.as_str().ok_or("invalid_request"))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            title,
            participants,
        })
    }
}

async fn resolve_user<I: Invoker, S: Session>(
    invoker: &I,
    session: &S,
    value: &str,
) -> Result<t::User> {
    let (id, users) = if let Some(id) = numeric(value) {
        let peer = PeerId::user(id).ok_or("invalid_request")?;
        let cached = session
            .peer(peer)
            .await
            .map_err(|_| "unavailable")?
            .and_then(|p| p.auth());
        let auth = match cached {
            Some(auth) => auth,
            None => {
                if let Ok(e::contacts::Contacts::Contacts(contacts)) =
                    invoker.invoke(&f::contacts::GetContacts { hash: 0 }).await
                {
                    if let Some(user) = exact_user(contacts.users, id) {
                        return Ok(user);
                    }
                }
                crate::history_page::resolve_stored_user(invoker, peer)
                    .await?
                    .auth
            }
        };
        let input: e::InputPeer = grammers_session::types::PeerRef { id: peer, auth }.into();
        let e::InputPeer::User(input) = input else {
            return Err("not_found");
        };
        let users = invoker
            .invoke(&f::users::GetUsers {
                id: vec![e::InputUser::User(t::InputUser {
                    user_id: id,
                    access_hash: input.access_hash,
                })],
            })
            .await
            .map_err(|_| "unavailable")?;
        (id, users)
    } else {
        let username = value.strip_prefix('@').ok_or("invalid_request")?;
        if !(5..=32).contains(&username.len())
            || !username.as_bytes()[0].is_ascii_alphabetic()
            || !username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err("invalid_request");
        }
        let e::contacts::ResolvedPeer::Peer(found) = invoker
            .invoke(&f::contacts::ResolveUsername {
                username: username.to_owned(),
                referer: None,
            })
            .await
            .map_err(|_| "unavailable")?;
        let e::Peer::User(peer) = found.peer else {
            return Err("not_found");
        };
        (peer.user_id, found.users)
    };
    exact_user(users, id).ok_or("not_found")
}

fn exact_user(users: Vec<e::User>, id: i64) -> Option<t::User> {
    users.into_iter().find_map(|user| match user {
        e::User::User(user) if user.id == id && !user.min && user.access_hash.is_some() => {
            Some(user)
        }
        _ => None,
    })
}

async fn prepare<I: Invoker, S: Session>(
    invoker: &I,
    session: &S,
    actor: i64,
    request: &Request<'_>,
) -> Result<(Value, Vec<e::InputUser>)> {
    let mut participants = Vec::new();
    let mut users = Vec::new();
    let mut ids = HashSet::new();
    for value in &request.participants {
        let user = resolve_user(invoker, session, value).await?;
        if user.id == actor || !ids.insert(user.id) {
            return Err("invalid_request");
        }
        let name = [user.first_name, user.last_name]
            .into_iter()
            .flatten()
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let name = if name.is_empty() {
            user.username.unwrap_or_else(|| user.id.to_string())
        } else {
            name
        };
        participants.push(json!({"id":user.id.to_string(),"name":name}));
        users.push(e::InputUser::User(t::InputUser {
            user_id: user.id,
            access_hash: user.access_hash.ok_or("not_found")?,
        }));
    }
    Ok((
        json!({"operation":"group_create","actor_id":actor.to_string(),
        "conversation_kind":"group","participants":participants}),
        users,
    ))
}

/// Durable claim of one admin mutation, shared with forum topic creation.
pub(crate) struct Journal<'a> {
    pub(crate) config: &'a Config,
    pub(crate) id: &'a str,
}

impl Journal<'_> {
    pub(crate) fn open(&self) -> Result<Connection> {
        let db = Connection::open(&self.config.db).map_err(|_| "unavailable")?;
        db.busy_timeout(Duration::from_secs(2))
            .map_err(|_| "unavailable")?;
        db.execute_batch(
            "PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS rust_group_create (
              user TEXT NOT NULL, account TEXT NOT NULL, request TEXT NOT NULL,
              intent TEXT NOT NULL, result TEXT NOT NULL, PRIMARY KEY (user,account,request)
            );",
        )
        .map_err(|_| "unavailable")?;
        Ok(db)
    }

    pub(crate) fn read(&self, db: &Connection) -> Result<Option<(String, Value)>> {
        let row: Option<(String, String)> = db.query_row(
            "SELECT intent,result FROM rust_group_create WHERE user=?1 AND account=?2 AND request=?3",
            params![self.config.user, self.config.account, self.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional().map_err(|_| "unavailable")?;
        row.map(|(intent, body)| {
            serde_json::from_str(&body)
                .map(|result| (intent, result))
                .map_err(|_| "unknown")
        })
        .transpose()
    }

    pub(crate) fn claim(&self, intent: &str, result: &Value) -> Result<Option<Value>> {
        let mut db = self.open()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "unavailable")?;
        if let Some((old, result)) = self.read(&tx)? {
            return if old == intent {
                Ok(Some(result))
            } else {
                Err("invalid_request")
            };
        }
        tx.execute(
            "INSERT INTO rust_group_create VALUES (?1,?2,?3,?4,?5)",
            params![
                self.config.user,
                self.config.account,
                self.id,
                intent,
                result.to_string()
            ],
        )
        .map_err(|_| "unavailable")?;
        tx.commit().map_err(|_| "unavailable")?;
        Ok(None)
    }

    pub(crate) fn release(&self) -> Result<()> {
        self.open()?
            .execute(
                "DELETE FROM rust_group_create WHERE user=?1 AND account=?2 AND request=?3",
                params![self.config.user, self.config.account, self.id],
            )
            .map(|_| ())
            .map_err(|_| "unknown")
    }

    pub(crate) fn save(&self, result: &Value) -> Result<()> {
        self.open()?.execute(
            "UPDATE rust_group_create SET result=?4 WHERE user=?1 AND account=?2 AND request=?3",
            params![self.config.user, self.config.account, self.id, result.to_string()],
        ).map(|_| ()).map_err(|_| "unknown")
    }
}

fn created_id(updates: e::Updates, title: &str) -> Option<i64> {
    let (chats, updates) = match updates {
        e::Updates::Updates(value) => (value.chats, value.updates),
        e::Updates::Combined(value) => (value.chats, value.updates),
        _ => return None,
    };
    let mut ids = updates.iter().filter_map(|update| match update {
        e::Update::NewMessage(message) => match &message.message {
            e::Message::Service(service)
                if matches!(service.action, e::MessageAction::ChatCreate(_)) =>
            {
                if let e::Peer::Chat(chat) = &service.peer_id {
                    Some(chat.chat_id)
                } else {
                    None
                }
            }
            _ => None,
        },
        _ => None,
    });
    let service_id = ids.next();
    if ids.next().is_some() {
        return None;
    }
    let mut matching = chats.iter().filter_map(|row| match row {
        e::Chat::Chat(chat)
            if chat.id > 0
                && chat.creator
                && chat.title == title
                && service_id.is_none_or(|id| id == chat.id) =>
        {
            Some(chat.id)
        }
        _ => None,
    });
    let id = matching.next()?;
    matching.next().is_none().then_some(id)
}

async fn read_back<I: Invoker>(
    invoker: &I,
    journal: &Journal<'_>,
    mut result: Value,
) -> Result<Value> {
    if result["status"] != "unknown" {
        return Ok(result);
    }
    let Some(id) = result["peer_id"]
        .as_str()
        .and_then(|peer| peer.strip_prefix('-'))
        .and_then(numeric)
    else {
        return Ok(result);
    };
    let Ok(e::messages::ChatFull::Full(response)) = invoker
        .invoke(&f::messages::GetFullChat { chat_id: id })
        .await
    else {
        return Ok(result);
    };
    let Some(chat) = response.chats.into_iter().find_map(|row| match row {
        e::Chat::Chat(chat) if chat.id == id && chat.creator && !chat.left && !chat.deactivated => {
            Some(chat)
        }
        _ => None,
    }) else {
        return Ok(result);
    };
    // A group existence check alone does not establish the requested title
    // or membership. The full unfiltered participant list is authoritative.
    if result["title"].as_str() != Some(chat.title.as_str()) {
        return Ok(result);
    }
    let e::ChatFull::Full(full) = response.full_chat else {
        return Ok(result);
    };
    let e::ChatParticipants::Participants(participants) = full.participants else {
        return Ok(result);
    };
    if full.id != id || participants.chat_id != id {
        return Ok(result);
    }
    let mut members = HashSet::new();
    for participant in participants.participants {
        let user_id = match participant {
            e::ChatParticipant::Participant(row) => row.user_id,
            e::ChatParticipant::Creator(row) => row.user_id,
            e::ChatParticipant::Admin(row) => row.user_id,
        };
        if user_id <= 0 || !members.insert(user_id) {
            return Ok(result);
        }
    }
    let Some(actor) = result["actor_id"].as_str().and_then(numeric) else {
        return Ok(result);
    };
    if !members.contains(&actor) {
        return Ok(result);
    }
    let Some(expected) = result["participant_ids"].as_array() else {
        return Ok(result);
    };
    let Some(ack_missing) = result["missing_invitees"].as_array() else {
        return Ok(result);
    };
    let mut missing = Vec::new();
    for participant in expected {
        let Some(user_id) = participant.as_str().and_then(numeric) else {
            return Ok(result);
        };
        if !members.contains(&user_id) {
            if !ack_missing.contains(participant) {
                // Unexpectedly absent is not a successful invite receipt.
                return Ok(result);
            }
            missing.push(participant.clone());
        }
    }
    result["status"] = json!(if missing.is_empty() { "complete" } else { "partial" });
    result["missing_invitees"] = json!(missing);
    result["readback_verified"] = json!(true);
    result.as_object_mut().unwrap().remove("error");
    journal.save(&result)?;
    Ok(result)
}

async fn submit<I: Invoker>(
    invoker: &I,
    journal: &Journal<'_>,
    title: &str,
    users: Vec<e::InputUser>,
    mut result: Value,
) -> std::result::Result<Value, GroupCreateError> {
    // Client::invoke in the pinned library sends one raw request to the home DC.
    let response = match invoker
        .invoke(&f::messages::CreateChat {
            users,
            title: title.into(),
            ttl_period: None,
        })
        .await
    {
        Ok(e::messages::InvitedUsers::Users(response)) => response,
        Err(InvocationError::Rpc(error)) => {
            journal.release()?;
            return Err(GroupCreateError {
                code: "provider_rejected",
                no_effect: true,
                rpc_error: Some(error.name),
            });
        }
        Err(_) => return Ok(result),
    };
    let Some(id) = created_id(response.updates, title) else {
        return Ok(result);
    };
    result["peer_id"] = json!(format!("-{id}"));
    result["missing_invitees"] = json!(response
        .missing_invitees
        .into_iter()
        .map(|entry| {
            let e::MissingInvitee::Invitee(entry) = entry;
            entry.user_id.to_string()
        })
        .collect::<Vec<_>>());
    journal.save(&result)?;
    Ok(read_back(invoker, journal, result).await?)
}

pub(crate) async fn execute<I: Invoker, S: Session>(
    invoker: &I,
    session: &S,
    config: &Config,
    actor: i64,
    input: &Value,
) -> std::result::Result<Value, GroupCreateError> {
    let phase = input["phase"].as_str().ok_or("invalid_request")?;
    let payload = &input["payload"];
    if phase == "prepare" {
        let request = Request::parse(payload)?;
        let (resolved, _) = prepare(invoker, session, actor, &request).await?;
        return Ok(
            json!({"ok":true,"account_id":config.account,"operation":"group_create","resolved":resolved}),
        );
    }
    let id = input["request_id"]
        .as_str()
        .and_then(|id| {
            id.strip_prefix("action_")
                .filter(|hex| {
                    hex.len() == 64
                        && hex
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
                .map(|_| id)
        })
        .ok_or("invalid_request")?;
    let journal = Journal { config, id };
    let prior = journal.read(&journal.open()?)?;
    if phase == "status" {
        let (_, result) = prior.ok_or("not_found")?;
        return Ok(read_back(invoker, &journal, result).await?);
    }
    if phase != "execute" {
        return Err("invalid_request".into());
    }
    let intent = crate::native::hash(payload.to_string().as_bytes());
    if let Some((old, result)) = prior {
        if old != intent {
            return Err("invalid_request".into());
        }
        return Ok(read_back(invoker, &journal, result).await?);
    }
    let request = Request::parse(payload)?;
    let (resolved, users) = tokio::time::timeout(
        Duration::from_secs(30),
        prepare(invoker, session, actor, &request),
    )
    .await
    .map_err(|_| GroupCreateError::not_submitted("unavailable"))?
    .map_err(GroupCreateError::not_submitted)?;
    if payload.get("prepared") != Some(&resolved) {
        return Err("invalid_request".into());
    }
    let result = json!({"ok":true,"account_id":config.account,"operation":"group_create",
        "status":"unknown","peer_id":"","conversation_kind":"group","title":request.title,"actor_id":actor.to_string(),
        "participant_ids":resolved["participants"].as_array().unwrap().iter().map(|row| &row["id"]).collect::<Vec<_>>(),
        "receipt":format!("telegram-admin:{id}"),"error":"provider_outcome_unknown"});
    if let Some(prior) = journal.claim(&intent, &result)? {
        return Ok(read_back(invoker, &journal, prior).await?);
    }
    submit(invoker, &journal, request.title, users, result).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durable_claim_survives_connections_and_rejects_changed_intent() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            user: "fixture".into(),
            account: "telegram:123".into(),
            db: dir
                .path()
                .join("store.sqlite")
                .to_string_lossy()
                .into_owned(),
            token_file: String::new(),
        };
        let pending = json!({"status":"unknown","peer_id":""});
        let journal = || Journal {
            config: &config,
            id: "fixture-request",
        };
        assert_eq!(journal().claim("original", &pending).unwrap(), None);
        assert_eq!(
            journal().claim("original", &pending).unwrap(),
            Some(pending.clone())
        );
        assert_eq!(journal().claim("changed", &pending), Err("invalid_request"));
        let verified = json!({"status":"complete","peer_id":"-51"});
        journal().save(&verified).unwrap();
        assert_eq!(
            journal().claim("original", &pending).unwrap(),
            Some(verified)
        );
    }
}
