use grammers_session::{Session,storages::SqliteSession,types::{UpdateState,UpdatesState},updates::{MessageBoxes,UpdatesLike}};
use grammers_tl_types::{enums as e,types as t};
mod fixtures;

#[test]
fn incoming_forum_replies_preserve_both_topic_and_parent() {
    use grammers_tl_types::{Deserializable, Serializable};
    for (forum, top, expected) in [(true, None, Some("77")), (true, Some(42i32), Some("42")), (false, None, None)] {
        let e::Message::Message(mut message) = fixtures::raw_message_id(None, 78) else { unreachable!() };
        let mut bytes = Vec::new();
        let flags = (1i32 << 4) | ((forum as i32) << 3) | ((top.is_some() as i32) << 1);
        flags.serialize(&mut bytes);
        77i32.serialize(&mut bytes);
        if let Some(id) = top { id.serialize(&mut bytes); }
        message.reply_to = Some(e::MessageReplyHeader::Header(t::MessageReplyHeader::from_bytes(&bytes).unwrap()));
        let event = e::Update::NewMessage(t::UpdateNewMessage {
            message: e::Message::Message(message), pts: 10, pts_count: 1,
        });
        let body = userio_telegram_grammers::incoming::map_update("telegram:123", Some("1"), &event).unwrap();
        assert_eq!(body["message"]["provider_reply_to"], "77");
        assert_eq!(body["message"]["provider_thread_id"].as_str(), expected);
    }
}

fn batch(pts:i32,seq:i32)->UpdatesLike {
    UpdatesLike::Updates(e::Updates::Updates(t::Updates {
        updates:vec![e::Update::DeleteMessages(t::UpdateDeleteMessages { messages:vec![1],pts,pts_count:1 })],
        users:vec![],chats:vec![],date:101,seq,
    }))
}

#[test]
fn contiguous_new_message_maps_and_missing_position_is_not_delivered() {
    let mut boxes=MessageBoxes::new();
    boxes.set_state(t::updates::State { pts:10,qts:1,date:100,seq:1,unread_count:0 });
    let update=|pts,seq,id| UpdatesLike::Updates(e::Updates::Updates(t::Updates {
        updates:vec![e::Update::NewMessage(t::UpdateNewMessage { message:fixtures::raw_message_id(None,id),pts,pts_count:1 })],
        users:vec![],chats:vec![],date:101,seq,
    }));
    let (events,_,_)=boxes.process_updates(update(11,2,2)).unwrap();
    let mapped:Vec<_>=events.iter().filter_map(|(event,_)|userio_telegram_grammers::incoming::map_update("telegram:123",Some("1"),event)).collect();
    assert_eq!(mapped.len(),1);
    assert_eq!(mapped[0]["message"]["peer_id"],"1");
    assert_eq!(mapped[0]["message"]["message_id"],"telegram:123|1:2");
    assert_eq!(mapped[0]["message"]["body"],"Synthetic message");
    assert_eq!(boxes.session_state().pts,11);
    let missing=boxes.process_updates(update(13,3,3));
    assert!(missing.is_err() || missing.unwrap().0.is_empty());
    assert_eq!(boxes.session_state().pts,11);
}

#[tokio::test(flavor="current_thread")]
async fn public_message_boxes_observe_state_without_network() {
    let root=tempfile::tempdir().unwrap();
    let path=root.path().join("session.sqlite");
    let session=SqliteSession::open(&path).await.unwrap();
    let baseline=UpdatesState { pts:10,qts:1,date:100,seq:1,channels:vec![] };
    session.set_update_state(UpdateState::All(baseline.clone())).await.unwrap();
    let mut boxes=MessageBoxes::new();
    boxes.set_state(t::updates::State { pts:10,qts:1,date:100,seq:1,unread_count:0 });
    assert_eq!(boxes.process_updates(batch(11,2)).unwrap().0.len(),1);
    assert_eq!(boxes.session_state().pts,11);
    assert_eq!(session.updates_state().await.unwrap().pts,10);
    let missing=boxes.process_updates(batch(13,3));
    assert!(missing.is_err() || missing.unwrap().0.is_empty());
    assert_eq!(boxes.session_state().pts,11);
    drop(session);
    let reopened=SqliteSession::open(path).await.unwrap();
    assert_eq!(reopened.updates_state().await.unwrap().pts,10);
    println!("contiguous memory=11; withheld session and reopened=10; missing not delivered");
}
