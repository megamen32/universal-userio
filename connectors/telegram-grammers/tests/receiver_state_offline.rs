use grammers_session::{Session,storages::SqliteSession,types::{UpdateState,UpdatesState},updates::{MessageBoxes,UpdatesLike}};
use grammers_tl_types::{enums as e,types as t};

fn batch(pts:i32,seq:i32)->UpdatesLike {
    UpdatesLike::Updates(e::Updates::Updates(t::Updates {
        updates:vec![e::Update::DeleteMessages(t::UpdateDeleteMessages { messages:vec![1],pts,pts_count:1 })],
        users:vec![],chats:vec![],date:101,seq,
    }))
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
