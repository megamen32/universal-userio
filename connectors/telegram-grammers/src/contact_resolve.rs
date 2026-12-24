//! Read-only username lookup in the same verified Telegram account.
//! Never imports contacts, looks up a phone number, sends a message or returns a phone.
use grammers_session::{
    types::{PeerAuth, PeerInfo},
    Session,
};
use grammers_tl_types::{enums as e, functions};
use opentele2_grammers::client::Invoker;
use serde_json::{json, Value};

pub(crate) fn username(input: &Value) -> Result<String, &'static str> {
    let name = input
        .as_object()
        .filter(|o| o.len() == 1)
        .and_then(|o| o.get("username"))
        .and_then(Value::as_str)
        .ok_or("invalid_request")?;
    if name.is_empty()
        || name.len() > 32
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        || !name.bytes().any(|c| c.is_ascii_alphabetic())
    {
        return Err("invalid_request");
    }
    Ok(name.to_owned())
}

pub(crate) async fn resolve<I: Invoker, S: Session>(
    invoker: &I,
    session: &S,
    name: &str,
) -> Result<Value, &'static str> {
    let e::contacts::ResolvedPeer::Peer(response) = invoker
        .invoke(&functions::contacts::ResolveUsername {
            username: name.to_owned(),
            referer: None,
        })
        .await
        .map_err(|error| match error {
            grammers_mtsender::InvocationError::Rpc(rpc)
                if rpc.code == 400 && rpc.name == "USERNAME_NOT_OCCUPIED" =>
            {
                "not_found"
            }
            grammers_mtsender::InvocationError::Rpc(rpc)
                if rpc.code == 400 && rpc.name == "USERNAME_INVALID" =>
            {
                "invalid_request"
            }
            _ => "unavailable",
        })?;
    // The first-contact interface opens a direct chat, not a group/channel.
    let e::Peer::User(peer) = response.peer else {
        return Err("not_found");
    };
    let user = response
        .users
        .iter()
        .find_map(|value| match value {
            e::User::User(user) if user.id == peer.user_id && peer.user_id > 0 => Some(user),
            _ => None,
        })
        .ok_or("not_found")?;
    let hash = user.access_hash.ok_or("unavailable")?;
    // Keep the access hash only in the connector's owned session.
    session
        .cache_peer(PeerInfo::User {
            id: user.id,
            auth: Some(PeerAuth::from_hash(hash)),
            bot: Some(user.bot),
            is_self: None,
        })
        .await
        .map_err(|_| "unavailable")?;
    let display = [
        user.first_name.as_deref().unwrap_or(""),
        user.last_name.as_deref().unwrap_or(""),
    ]
    .into_iter()
    .filter(|s| !s.trim().is_empty())
    .collect::<Vec<_>>()
    .join(" ");
    Ok(json!({"peer_id":user.id.to_string(),"name":display,"username":name}))
}
