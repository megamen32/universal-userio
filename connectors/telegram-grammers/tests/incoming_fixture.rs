//! Offline synthetic producer: no Telegram client or provider transport.
mod fixtures;
use grammers_tl_types::{enums as e, types as t};
use userio_telegram_grammers::incoming::{map_update, post_loopback};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let account = "telegram:123";
    let raw = fixtures::raw_message_id(None, 2);
    let update = e::Update::NewMessage(t::UpdateNewMessage { message: raw, pts: 1, pts_count: 1 });
    let payload = map_update(account, "1", &update).expect("synthetic incoming message");
    assert!(map_update(account, "2", &update).is_none());
    let e::Update::NewMessage(mut wrong_direction) = update.clone() else { unreachable!() };
    let e::Message::Message(ref mut outgoing) = wrong_direction.message else { unreachable!() };
    outgoing.out = true;
    assert!(map_update(account, "1", &e::Update::NewMessage(wrong_direction)).is_none());
    let unsupported = e::Update::EditMessage(t::UpdateEditMessage { message: fixtures::raw_message_id(None, 2), pts: 1, pts_count: 1 });
    assert!(map_update(account, "1", &unsupported).is_none());
    post_loopback(&args[1], &args[2], &payload).expect("local ingress");
}
