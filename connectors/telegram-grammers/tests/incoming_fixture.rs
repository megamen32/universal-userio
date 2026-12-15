//! Offline synthetic producer: no Telegram client or provider transport.
mod fixtures;
use grammers_tl_types::{enums as e, types as t};
use userio_telegram_grammers::incoming::{consume, Binding};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let account = "telegram:123";
    let raw = fixtures::raw_message_id(None, 2);
    let update = e::Update::NewMessage(t::UpdateNewMessage { message: raw, pts: 1, pts_count: 1 });
    let binding = Binding::new(account, "1", &args[1], &args[2]).expect("binding");
    let e::Update::NewMessage(mut wrong_direction) = update.clone() else { unreachable!() };
    let e::Message::Message(ref mut outgoing) = wrong_direction.message else { unreachable!() };
    outgoing.out = true;
    let unsupported = e::Update::EditMessage(t::UpdateEditMessage { message: fixtures::raw_message_id(None, 2), pts: 1, pts_count: 1 });
    let mut wrong_peer = update.clone();
    if let e::Update::NewMessage(ref mut raw) = wrong_peer {
        if let e::Message::Message(ref mut message) = raw.message { message.peer_id = e::Peer::User(t::PeerUser { user_id: 2 }); }
    }
    let mut stream = vec![(account.into(), unsupported), (account.into(), e::Update::NewMessage(wrong_direction)),
                          (account.into(), wrong_peer), ("telegram:other".into(), update.clone()), (account.into(), update)].into_iter();
    assert_eq!(consume(&binding, &mut stream, || false).unwrap(), 1);
    let mut after_stop = vec![(account.into(), e::Update::NewMessage(t::UpdateNewMessage { message: fixtures::raw_message_id(None, 3), pts: 2, pts_count: 1 }))].into_iter();
    assert_eq!(consume(&binding, &mut after_stop, || true).unwrap(), 0);
    assert_eq!(after_stop.len(), 1);
}
