use grammers_mtsender::InvocationError;
use grammers_tl_types::{
    enums as e, functions as f, types as t, Deserializable, Identifiable, Serializable,
};
use std::sync::atomic::{AtomicBool, Ordering};

fn user() -> e::User {
    let mut bytes = Vec::new();
    0xb1b8cc83u32.serialize(&mut bytes);
    3i32.serialize(&mut bytes);
    0i32.serialize(&mut bytes);
    99i64.serialize(&mut bytes);
    456i64.serialize(&mut bytes);
    "Fixture".to_owned().serialize(&mut bytes);
    e::User::from_bytes(&bytes).unwrap()
}

fn chat(id: i64) -> e::Chat {
    e::Chat::Chat(t::Chat {
        creator: true,
        left: false,
        deactivated: false,
        call_active: false,
        call_not_empty: false,
        noforwards: false,
        id,
        title: match id {
            51 => "Fixture group",
            _ => "Fixture partial",
        }
        .to_owned(),
        photo: e::ChatPhoto::Empty,
        participants_count: if id==51 {2} else {1},
        date: 0,
        version: 1,
        migrated_to: None,
        admin_rights: None,
        default_banned_rights: None,
    })
}

pub fn invoke(
    id: u32,
    args: &[u8],
    read_failed: &AtomicBool,
) -> Option<Result<Vec<u8>, InvocationError>> {
    let mode = std::env::var_os("USERIO_TEST_GROUP_CREATE_MODE")
        .and_then(|path| std::fs::read_to_string(path).ok());
    let result = if id == f::users::GetUsers::CONSTRUCTOR_ID {
        let request = f::users::GetUsers::from_bytes(args).unwrap();
        if request.id == vec![e::InputUser::UserSelf] {
            return None;
        }
        assert!(matches!(
            request.id.as_slice(),
            [e::InputUser::User(t::InputUser {
                user_id: 99,
                access_hash: 456
            })]
        ));
        vec![user()].to_bytes()
    } else if id == f::contacts::ResolveUsername::CONSTRUCTOR_ID {
        if mode.as_deref() == Some("prepare-fails") {
            std::fs::write(
                std::env::var_os("USERIO_TEST_GROUP_CREATE_MODE").unwrap(),
                "normal",
            )
            .unwrap();
            return Some(Err(InvocationError::Dropped(
                "synthetic resolution failure",
            )));
        }
        assert_eq!(
            f::contacts::ResolveUsername::from_bytes(args)
                .unwrap()
                .username,
            "fixture_peer"
        );
        e::contacts::ResolvedPeer::Peer(t::contacts::ResolvedPeer {
            peer: e::Peer::User(t::PeerUser { user_id: 99 }),
            chats: vec![],
            users: vec![user()],
        })
        .to_bytes()
    } else if id == f::messages::CreateChat::CONSTRUCTOR_ID {
        let request = f::messages::CreateChat::from_bytes(args).unwrap();
        assert!(request.ttl_period.is_none());
        assert!(matches!(
            request.users.as_slice(),
            [e::InputUser::User(t::InputUser {
                user_id: 99,
                access_hash: 456
            })]
        ));
        if mode.as_deref() == Some("rpc-refusal") {
            return Some(Err(InvocationError::Rpc(
                t::RpcError {
                    error_code: 400,
                    error_message: "USER_PRIVACY_RESTRICTED".into(),
                }
                .into(),
            )));
        }
        let (id, missing_invitees) = match request.title.as_str() {
            "Fixture group" => (51, vec![]),
            "Fixture partial" => (
                52,
                vec![e::MissingInvitee::Invitee(t::MissingInvitee {
                    user_id: 99,
                    premium_would_allow_invite: false,
                    premium_required_for_pm: false,
                })],
            ),
            "Fixture lost result" => {
                return Some(Err(InvocationError::Dropped("synthetic lost response")))
            }
            _ => panic!("unexpected fixture group"),
        };
        e::messages::InvitedUsers::Users(t::messages::InvitedUsers {
            updates: e::Updates::Updates(t::Updates {
                updates: vec![],
                users: vec![],
                chats: vec![chat(id)],
                date: 0,
                seq: 0,
            }),
            missing_invitees,
        })
        .to_bytes()
    } else if id == f::messages::GetFullChat::CONSTRUCTOR_ID {
        let request = f::messages::GetFullChat::from_bytes(args).unwrap();
        let id = request.chat_id;
        assert!(matches!(id, 51 | 52));
        if id == 52 && !read_failed.swap(true, Ordering::SeqCst) {
            return Some(Err(InvocationError::Dropped(
                "synthetic readback unavailable",
            )));
        }
        let mut members = vec![e::ChatParticipant::Creator(t::ChatParticipantCreator {
            user_id: 123, rank: None,
        })];
        if id == 51 && mode.as_deref()!=Some("wrong-members") {
            members.push(e::ChatParticipant::Participant(t::ChatParticipant {
                user_id:99,inviter_id:123,date:0,rank:None,
            }));
        }
        e::messages::ChatFull::Full(t::messages::ChatFull {
            full_chat:e::ChatFull::Full(t::ChatFull {
                can_set_username:false,has_scheduled:false,translations_disabled:false,has_welcome_messages:false,
                id,about:String::new(),
                participants:e::ChatParticipants::Participants(t::ChatParticipants{chat_id:id,participants:members,version:1}),
                chat_photo:None,
                notify_settings:e::PeerNotifySettings::Settings(t::PeerNotifySettings {
                    show_previews:None,silent:None,mute_until:None,ios_sound:None,android_sound:None,other_sound:None,
                    stories_muted:None,stories_hide_sender:None,stories_ios_sound:None,stories_android_sound:None,stories_other_sound:None,
                }),
                exported_invite:None,bot_info:None,pinned_msg_id:None,folder_id:None,call:None,ttl_period:None,
                groupcall_default_join_as:None,theme_emoticon:None,requests_pending:None,recent_requesters:None,
                available_reactions:None,reactions_limit:None,
            }),
            chats:vec![chat(id)],users:vec![],
        }).to_bytes()
    } else {
        return None;
    };
    Some(Ok(result))
}
