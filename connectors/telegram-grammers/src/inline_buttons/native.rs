use super::{
    bot::Bot,
    journal::{Journal, Request},
    Result,
};
use grammers_tl_types::{enums as e, functions, types as t};
use opentele2_grammers::client::Invoker;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

const RPC: Duration = Duration::from_secs(6);

pub(super) async fn resolve_bot<I: Invoker>(invoker: &I, bot: &Bot) -> Result<e::InputUser> {
    let e::contacts::ResolvedPeer::Peer(result) = tokio::time::timeout(
        RPC,
        invoker.invoke(&functions::contacts::ResolveUsername {
            username: bot.username.clone(),
            referer: None,
        }),
    )
    .await
    .map_err(|_| "unavailable")?
    .map_err(|_| "unavailable")?;
    if !matches!(result.peer, e::Peer::User(ref u) if u.user_id == bot.id) {
        return Err("forbidden");
    }
    result
        .users
        .into_iter()
        .find_map(|user| {
            let e::User::User(user) = user else {
                return None;
            };
            if user.id != bot.id || !user.bot || user.min || user.deleted {
                return None;
            }
            Some(e::InputUser::User(t::InputUser {
                user_id: user.id,
                access_hash: user.access_hash?,
            }))
        })
        .ok_or("unavailable")
}

fn markup_matches(markup: Option<&e::ReplyMarkup>, request: &Request) -> bool {
    let Some(e::ReplyMarkup::ReplyInlineMarkup(markup)) = markup else {
        return false;
    };
    let [e::KeyboardInlineButtonRow::Row(row)] = markup.rows.as_slice() else {
        return false;
    };
    row.buttons.len() == request.intent.buttons.len() &&
        row.buttons.iter().zip(&request.intent.buttons).enumerate().all(|(i,(button,expected))| {
            let e::KeyboardInlineButton::Button(button) = button else { return false; };
            button.text == expected.text && matches!(&button.r#type,
                e::InlineButtonType::Callback(v) if !v.requires_password && v.data == format!("{}:{i}",request.key).as_bytes())
        })
}

fn result_matches(result: &e::BotInlineResult, request: &Request) -> bool {
    let e::BotInlineResult::Result(result) = result else {
        return false;
    };
    let e::BotInlineMessage::Text(text) = &result.send_message else {
        return false;
    };
    result.id == request.key
        && result.r#type == "article"
        && text.message == request.intent.text.trim_end()
        && markup_matches(text.reply_markup.as_ref(), request)
}

pub(super) async fn query<I: Invoker>(
    invoker: &I,
    peer: e::InputPeer,
    user: e::InputUser,
    actor: i64,
    bot: Bot,
    path: &Path,
    scope: &str,
    request: &Request,
) -> Result<i64> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let (path, scope, key, intent) = (
        path.to_owned(),
        scope.to_owned(),
        request.key.clone(),
        request.intent.clone(),
    );
    let mut pump = tokio::task::spawn_blocking(move || {
        let journal = Journal::open(&path, &scope)?;
        let mut offset = None;
        while !flag.load(Ordering::Acquire) {
            offset = bot.pump(&journal, offset, 1, Some((actor, &key, &intent)))?;
        }
        Ok::<(), &'static str>(())
    });
    let wire = functions::messages::GetInlineBotResults {
        bot: user,
        peer,
        geo_point: None,
        query: request.key.clone(),
        offset: String::new(),
    };
    let fetched = tokio::select! {
        finished = &mut pump => { let _ = finished; return Err("unavailable"); },
        result = tokio::time::timeout(RPC,invoker.invoke(&wire)) => result,
    };
    stop.store(true, Ordering::Release);
    // Join the sole poller before another call can poll this bot.
    let _ = pump.await;
    let e::messages::BotResults::Results(results) = fetched
        .map_err(|_| "unavailable")?
        .map_err(|_| "unavailable")?;
    match results.results.as_slice() {
        [result] if result_matches(result, request) => Ok(results.query_id),
        _ => Err("unavailable"),
    }
}

pub(super) enum Submission {
    Locator(i32),
    Refused,
    NeedsReadback,
}

pub(super) async fn send<I: Invoker>(
    invoker: &I,
    peer: e::InputPeer,
    query_id: i64,
    request: &Request,
) -> Submission {
    let wire = functions::messages::SendInlineBotResult {
        silent: false,
        background: false,
        clear_draft: false,
        hide_via: false,
        peer,
        reply_to: None,
        random_id: request.random_id,
        query_id,
        id: request.key.clone(),
        schedule_date: None,
        send_as: None,
        quick_reply_shortcut: None,
        allow_paid_stars: None,
    };
    let updates = match tokio::time::timeout(RPC, invoker.invoke(&wire)).await {
        Ok(Ok(e::Updates::UpdateShortSentMessage(v))) if v.id > 0 && v.out => {
            return Submission::Locator(v.id)
        }
        Ok(Ok(e::Updates::Updates(v))) => v.updates,
        Ok(Ok(e::Updates::Combined(v))) => v.updates,
        Ok(Err(grammers_mtsender::InvocationError::Rpc(error)))
            if matches!(
                error.name.as_str(),
                "QUERY_ID_INVALID"
                    | "RESULT_ID_INVALID"
                    | "PEER_ID_INVALID"
                    | "CHAT_WRITE_FORBIDDEN"
                    | "USER_IS_BLOCKED"
                    | "YOU_BLOCKED_USER"
                    | "CHAT_RESTRICTED"
            ) =>
        {
            return Submission::Refused
        }
        _ => return Submission::NeedsReadback,
    };
    let ids: Vec<_> = updates
        .into_iter()
        .filter_map(|update| match update {
            e::Update::MessageId(v) if v.random_id == request.random_id && v.id > 0 => Some(v.id),
            _ => None,
        })
        .collect();
    match ids.as_slice() {
        [id] => Submission::Locator(*id),
        _ => Submission::NeedsReadback,
    }
}

fn matched(item: e::Message, peer_id: i64, actor: i64, request: &Request) -> Option<i32> {
    let e::Message::Message(item) = item else {
        return None;
    };
    let matches_peer = match item.peer_id {
        e::Peer::User(user) => user.user_id == peer_id,
        e::Peer::Chat(chat) => -chat.chat_id == peer_id,
        _ => false,
    };
    let own = match item.from_id {
        Some(e::Peer::User(user)) => user.user_id == actor,
        None => item.out || peer_id == actor,
        _ => false,
    };
    (matches_peer
        && own
        && item.id > 0
        && item.fwd_from.is_none()
        && item.via_bot_id == Some(request.bot_id)
        && item.message == request.intent.text.trim_end()
        && markup_matches(item.reply_markup.as_ref(), request))
    .then_some(item.id)
}

pub(super) async fn readback<I: Invoker>(
    invoker: &I,
    peer: e::InputPeer,
    peer_id: &str,
    actor: i64,
    request: &Request,
) -> Option<i32> {
    let peer_id = peer_id.parse::<i64>().ok()?;
    if let Some(id) = request.locator {
        if let Ok(Ok(items)) =
            tokio::time::timeout(RPC, crate::operations::message(invoker, id)).await
        {
            if crate::provider::unpack(items)
                .ok()?
                .into_iter()
                .any(|item| matched(item, peer_id, actor, request) == Some(id))
            {
                return Some(id);
            }
        }
    }
    let items = tokio::time::timeout(RPC, crate::operations::history(invoker, peer, 50))
        .await
        .ok()?
        .ok()?;
    let ids: Vec<_> = crate::provider::unpack(items)
        .ok()?
        .into_iter()
        .filter_map(|item| matched(item, peer_id, actor, request))
        .collect();
    match ids.as_slice() {
        [id] => Some(*id),
        _ => None,
    }
}
