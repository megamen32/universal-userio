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

// Reserve two seconds of the five-second HTTP deadline for queueing and transport.
const LOOKUP_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);

pub(crate) async fn resolve<I: Invoker, S: Session>(
    invoker: &I,
    session: &S,
    name: &str,
) -> Result<Value, &'static str> {
    // The core has a five-second HTTP deadline. Do not retain the serial
    // connector owner after the original caller has stopped waiting.
    tokio::time::timeout(LOOKUP_BUDGET, resolve_inner(invoker, session, name))
        .await
        .map_err(|_| "unavailable")?
}

async fn resolve_inner<I: Invoker, S: Session>(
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

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_session::storages::MemorySession;
    use std::{sync::atomic::{AtomicBool, Ordering}, time::Duration};

    #[tokio::test(start_paused = true)]
    async fn username_lookup_leaves_margin_before_core_http_deadline() {
        struct Slow { started: AtomicBool, finished: AtomicBool }
        impl Invoker for Slow {
            async fn invoke<R:grammers_tl_types::RemoteCall+Sync>(&self, _: &R)
                -> Result<R::Return,grammers_mtsender::InvocationError> {
                self.started.store(true, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_secs(5)).await;
                self.finished.store(true, Ordering::SeqCst);
                Err(grammers_mtsender::InvocationError::Rpc(grammers_mtsender::RpcError {
                    code: 500, name: "SYNTHETIC".into(), value: None, caused_by: None,
                }))
            }
        }
        let session=MemorySession::default();
        let slow=Slow { started:AtomicBool::new(false), finished:AtomicBool::new(false) };
        let start=tokio::time::Instant::now();
        assert_eq!(resolve(&slow,&session,"synthetic_peer").await,Err("unavailable"));
        assert!(slow.started.load(Ordering::SeqCst));
        assert!(!slow.finished.load(Ordering::SeqCst),"lookup outlived the core deadline margin");
        assert!(start.elapsed() + Duration::from_secs(2) <= Duration::from_secs(5));
    }
}
