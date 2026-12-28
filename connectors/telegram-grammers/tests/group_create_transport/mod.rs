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
        participants_count: 2,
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
    } else if id == f::messages::GetChats::CONSTRUCTOR_ID {
        let request = f::messages::GetChats::from_bytes(args).unwrap();
        let [id @ (51 | 52)] = request.id.as_slice() else {
            panic!("unexpected readback")
        };
        if *id == 52 && !read_failed.swap(true, Ordering::SeqCst) {
            return Some(Err(InvocationError::Dropped(
                "synthetic readback unavailable",
            )));
        }
        e::messages::Chats::Chats(t::messages::Chats {
            chats: vec![chat(*id)],
        })
        .to_bytes()
    } else {
        return None;
    };
    Some(Ok(result))
}
