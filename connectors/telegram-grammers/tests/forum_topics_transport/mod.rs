//! Synthetic MTProto replies for forum topic listing and creation.
//! Channel 42 is a forum where the account may manage topics, 43 is an
//! ordinary supergroup, and 44 is a forum where the account is a plain member.
use grammers_mtsender::InvocationError;
use grammers_tl_types::{
    enums as e, functions as f, types as t, Deserializable, Identifiable, Serializable,
};

fn rights(manage_topics: bool) -> e::ChatAdminRights {
    e::ChatAdminRights::Rights(t::ChatAdminRights {
        change_info: false, post_messages: false, edit_messages: false, delete_messages: false,
        ban_users: false, invite_users: true, pin_messages: false, add_admins: false,
        anonymous: false, manage_call: false, other: true, manage_topics,
        post_stories: false, edit_stories: false, delete_stories: false,
        manage_direct_messages: false, manage_ranks: false, manage_linked_peers: false,
        manage_welcome_messages: false,
    })
}

fn channel(id: i64) -> e::Chat {
    e::Chat::Channel(t::Channel {
        creator: false, left: false, broadcast: false, verified: false, megagroup: true,
        restricted: false, signatures: false, min: false, scam: false, has_link: false,
        has_geo: false, slowmode_enabled: false, call_active: false, call_not_empty: false,
        fake: false, gigagroup: false, noforwards: false, join_to_send: false,
        join_request: false, forum: id != 43, stories_hidden: false, stories_hidden_min: false,
        stories_unavailable: false, signature_profiles: false, autotranslation: false,
        broadcast_messages_allowed: false, monoforum: false, forum_tabs: false, id,
        access_hash: Some(123), title: format!("Fixture forum {id}"), username: None,
        photo: e::ChatPhoto::Empty, date: 0, restriction_reason: None,
        admin_rights: (id == 42).then(|| rights(true)), banned_rights: None,
        default_banned_rights: None, participants_count: None, usernames: None,
        stories_max_id: None, color: None, profile_color: None, emoji_status: None,
        level: None, subscription_until_date: None, bot_verification_icon: None,
        send_paid_messages_stars: None, linked_monoforum_id: None, linked_community_id: None,
    })
}

fn topic(id: i32, title: &str, top_message: i32) -> e::ForumTopic {
    e::ForumTopic::Topic(t::ForumTopic {
        my: false, closed: false, pinned: false, short: false, hidden: false,
        title_missing: false, id, date: 1000 + id, peer: e::Peer::Channel(t::PeerChannel { channel_id: 42 }),
        title: title.into(), icon_color: 7322096, icon_emoji_id: None, top_message,
        read_inbox_max_id: 0, read_outbox_max_id: 0, unread_count: 0,
        unread_mentions_count: 0, unread_reactions_count: 0, unread_poll_votes_count: 0,
        from_id: e::Peer::User(t::PeerUser { user_id: 123 }),
        notify_settings: e::PeerNotifySettings::Settings(t::PeerNotifySettings {
            show_previews: None, silent: None, mute_until: None, ios_sound: None,
            android_sound: None, other_sound: None, stories_muted: None,
            stories_hide_sender: None, stories_ios_sound: None, stories_android_sound: None,
            stories_other_sound: None,
        }),
        draft: None,
    })
}

fn message(id: i32, date: i32) -> e::Message {
    let e::Message::Message(mut message) = super::fixtures::channel_message_id(None, id, 42) else {
        unreachable!()
    };
    message.date = date;
    e::Message::Message(message)
}

fn topics(topics: Vec<e::ForumTopic>, messages: Vec<e::Message>, count: i32) -> Vec<u8> {
    e::messages::ForumTopics::Topics(t::messages::ForumTopics {
        order_by_create_date: false, count, topics, messages, chats: vec![], users: vec![], pts: 1,
    })
    .to_bytes()
}

fn channel_id(peer: &e::InputPeer) -> i64 {
    match peer {
        e::InputPeer::Channel(peer) => {
            assert_eq!(peer.access_hash, 123);
            peer.channel_id
        }
        _ => panic!("forum request without a channel peer"),
    }
}

pub fn invoke(id: u32, args: &[u8]) -> Option<Result<Vec<u8>, InvocationError>> {
    let result = if id == f::channels::GetChannels::CONSTRUCTOR_ID {
        let request = f::channels::GetChannels::from_bytes(args).unwrap();
        let chats = request.id.iter().map(|input| match input {
            e::InputChannel::Channel(input) => channel(input.channel_id),
            _ => panic!("unexpected channel input"),
        }).collect();
        e::messages::Chats::Chats(t::messages::Chats { chats }).to_bytes()
    } else if id == f::messages::GetForumTopics::CONSTRUCTOR_ID {
        let request = f::messages::GetForumTopics::from_bytes(args).unwrap();
        let channel = channel_id(&request.peer);
        assert!(request.q.is_none() && (1..=100).contains(&request.limit));
        if channel == 44 {
            topics(vec![topic(1, "General", 1)], vec![message(1, 1500)], 1)
        } else {
            assert_eq!(channel, 42);
            match (request.offset_date, request.offset_id, request.offset_topic) {
                (0, 0, 0) => topics(
                    vec![topic(19, "  Exact topic  ", 25), topic(7, "Second", 9)],
                    vec![message(25, 1900), message(9, 1700)],
                    3,
                ),
                (1700, 9, 7) => topics(vec![topic(1, "General", 1)], vec![message(1, 1500)], 3),
                (1500, 1, 1) => topics(vec![], vec![], 3),
                cursor => panic!("unexpected forum cursor {cursor:?}"),
            }
        }
    } else if id == f::messages::CreateForumTopic::CONSTRUCTOR_ID {
        let request = f::messages::CreateForumTopic::from_bytes(args).unwrap();
        assert_eq!(channel_id(&request.peer), 42);
        assert!(request.send_as.is_none() && !request.title_missing && request.random_id != 0);
        match request.title.as_str() {
            "Fixture topic" => {}
            "Fixture lost" => return Some(Err(InvocationError::Dropped("synthetic lost response"))),
            title => panic!("unexpected topic title {title}"),
        }
        let service = e::Message::Service(t::MessageService {
            out: true, mentioned: false, media_unread: false, reactions_are_possible: false,
            silent: false, post: false, legacy: false, id: 31,
            from_id: Some(e::Peer::User(t::PeerUser { user_id: 123 })),
            peer_id: e::Peer::Channel(t::PeerChannel { channel_id: 42 }), saved_peer_id: None,
            reply_to: None, date: 3100,
            action: e::MessageAction::TopicCreate(t::MessageActionTopicCreate {
                title_missing: false, title: request.title.clone(), icon_color: 7322096,
                icon_emoji_id: None,
            }),
            reactions: None, ttl_period: None,
        });
        e::Updates::Updates(t::Updates {
            updates: vec![
                e::Update::MessageId(t::UpdateMessageId { id: 31, random_id: request.random_id }),
                e::Update::NewChannelMessage(t::UpdateNewChannelMessage { message: service, pts: 2, pts_count: 1 }),
            ],
            users: vec![], chats: vec![channel(42)], date: 0, seq: 0,
        })
        .to_bytes()
    } else if id == f::messages::GetForumTopicsById::CONSTRUCTOR_ID {
        let request = f::messages::GetForumTopicsById::from_bytes(args).unwrap();
        assert_eq!(channel_id(&request.peer), 42);
        assert_eq!(request.topics, vec![31]);
        topics(vec![topic(31, "Fixture topic", 31)], vec![], 1)
    } else {
        return None;
    };
    Some(Ok(result))
}
