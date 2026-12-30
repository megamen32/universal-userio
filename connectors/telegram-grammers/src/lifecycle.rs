use opentele2_grammers::client::Invoker;
use tokio::sync::{mpsc,oneshot};
use crate::{native::OwnershipGuard,provider::{self,Scope}};
use std::{path::PathBuf,sync::Arc};
pub enum UpdateEvent { Batch(grammers_tl_types::enums::Updates), Gap }

pub async fn verified_updates(
    verification: Result<(), &'static str>,
    updates: mpsc::Receiver<grammers_session::updates::UpdatesLike>,
    stop: oneshot::Receiver<()>,
    sink: mpsc::Sender<UpdateEvent>,
) -> Result<(), &'static str> {
    verified_updates_with_gap(verification,updates,stop,sink,None,false).await
}
async fn verified_updates_with_gap(
    verification: Result<(), &'static str>,
    mut updates: mpsc::Receiver<grammers_session::updates::UpdatesLike>,
    mut stop: oneshot::Receiver<()>,
    sink: mpsc::Sender<UpdateEvent>,
    gap:Option<(PathBuf,String)>,
    drain_on_stop:bool,
) -> Result<(), &'static str> {
    use grammers_session::updates::UpdatesLike;
    verification?;
    let mut draining=false;
    loop {
        tokio::select! {
            biased;
            _ = &mut stop, if !draining => { if !drain_on_stop { return Err("stopped"); } updates.close(); draining=true; },
            next = updates.recv() => match next {
                Some(UpdatesLike::Updates(batch)) => {
                    if sink.send(UpdateEvent::Batch(batch)).await.is_err() { return Err("sink closed"); }
                }
                None if draining => return Ok(()),
                Some(UpdatesLike::ConnectionClosed | UpdatesLike::MalformedUpdates) | None => {
                    if let Some((root,account))=&gap {
                        crate::incoming::record_gap(root,account).map_err(|_| "gap persistence failed")?;
                    }
                    tokio::select! { biased; _ = &mut stop => return Err("stopped"),
                        _ = sink.send(UpdateEvent::Gap) => return Err("update gap") }
                }
                Some(_) => return Err("unsupported update form"),
            }
        }
    }
}
#[cfg(test)]
mod incoming_handoff_tests {
    use super::*;
    use grammers_session::updates::UpdatesLike;
    use grammers_tl_types::{enums as e, types as t};
    #[tokio::test]
    async fn stored_direct_and_group_peers_use_their_cached_authority() {
        use grammers_session::{Session, storages::MemorySession, types::{PeerInfo,PeerAuth}};
        struct Never;
        impl Invoker for Never {
            async fn invoke<R:grammers_tl_types::RemoteCall+Sync>(&self, _: &R)->Result<R::Return,grammers_mtsender::InvocationError> { panic!("cached peer requires no network") }
        }
        let session=MemorySession::default();
        session.cache_peer(PeerInfo::User {id:42,auth:Some(PeerAuth::from_hash(123)),bot:Some(false),is_self:Some(false)}).await.unwrap();
        session.cache_peer(PeerInfo::Chat {id:7}).await.unwrap();
        for peer in ["42", "-7"] {
            let reference=crate::store::ScopedMessage {conversation_id:"room".into(),peer_id:peer.into(),message_id:"1".into(),provider_reply_to:None,provider_thread_id:None};
            assert_eq!(message_peer(None,&Never,&session,&reference).await.unwrap().id.bot_api_dialog_id().unwrap().to_string(),peer);
            assert_eq!(read_message_peer(None,&Never,&session,&reference).await.unwrap().id.bot_api_dialog_id().unwrap().to_string(),peer);
        }
        // Reaction admission remains cache-only; Never would panic on any network.
        let missing=crate::store::ScopedMessage {conversation_id:"room".into(),peer_id:"99".into(),message_id:"1".into(),provider_reply_to:None,provider_thread_id:None};
        assert!(message_peer(None,&Never,&session,&missing).await.is_err());
    }

    /// Answers one page of dialogs that holds user 99 and counts the lookups.
    struct Dialogs(std::sync::atomic::AtomicUsize);
    impl Invoker for Dialogs {
        async fn invoke<R:grammers_tl_types::RemoteCall+Sync>(&self,request:&R)->Result<R::Return,grammers_mtsender::InvocationError> {
            use grammers_tl_types::{Deserializable,Identifiable,Serializable,functions as f};
            assert_eq!(&request.to_bytes()[..4],&f::messages::GetDialogs::CONSTRUCTOR_ID.to_le_bytes());
            self.0.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
            let mut user=Vec::new();
            0xb1b8cc83u32.serialize(&mut user); 1i32.serialize(&mut user); 0i32.serialize(&mut user);
            99i64.serialize(&mut user); 456i64.serialize(&mut user);
            let page=e::messages::Dialogs::Dialogs(t::messages::Dialogs {
                dialogs:vec![],messages:vec![],chats:vec![],users:vec![e::User::from_bytes(&user).unwrap()] }).to_bytes();
            Ok(R::Return::from_bytes(&page).unwrap())
        }
    }

    #[tokio::test]
    async fn send_finds_a_first_writer_once_and_reports_a_stranger_as_not_submitted() {
        use grammers_session::storages::MemorySession;
        let (session,dialogs)=(MemorySession::default(),Dialogs(Default::default()));
        let reference=|peer:&str| crate::store::ScopedMessage {conversation_id:"room".into(),peer_id:peer.into(),message_id:"1".into(),provider_reply_to:None,provider_thread_id:None};
        for _ in 0..2 {
            let peer=send_peer(None,&dialogs,&session,&reference("99")).await.unwrap();
            assert_eq!(peer.auth.hash(),456);
        }
        assert_eq!(dialogs.0.load(std::sync::atomic::Ordering::SeqCst),1);
        assert_eq!(send_peer(None,&dialogs,&session,&reference("98")).await.err(),Some("not_submitted"));
    }
    #[tokio::test(start_paused = true)]
    async fn cold_read_recovery_leaves_margin_before_core_http_deadline() {
        use grammers_session::{Session,storages::MemorySession,types::PeerId};
        use std::sync::atomic::{AtomicBool,Ordering};
        struct Slow { started:AtomicBool, finished:AtomicBool }
        impl Invoker for Slow {
            async fn invoke<R:grammers_tl_types::RemoteCall+Sync>(&self,_:&R)->Result<R::Return,grammers_mtsender::InvocationError> {
                self.started.store(true,Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                self.finished.store(true,Ordering::SeqCst);
                Err(grammers_mtsender::InvocationError::Rpc(grammers_mtsender::RpcError {
                    code:500,name:"SYNTHETIC".into(),value:None,caused_by:None,
                }))
            }
        }
        let session=MemorySession::default();
        let slow=Slow {started:AtomicBool::new(false),finished:AtomicBool::new(false)};
        let reference=crate::store::ScopedMessage {conversation_id:"room".into(),peer_id:"99".into(),message_id:"1".into(),provider_reply_to:None,provider_thread_id:None};
        let start=tokio::time::Instant::now();
        assert!(read_message_peer(None,&slow,&session,&reference).await.is_err());
        assert!(slow.started.load(Ordering::SeqCst));
        assert!(!slow.finished.load(Ordering::SeqCst),"lookup outlived the core deadline margin");
        assert!(start.elapsed()<=std::time::Duration::from_secs(4));
        assert!(session.peer(PeerId::user(99).unwrap()).await.unwrap().is_none());
    }
    #[tokio::test(start_paused = true)]
    async fn stored_read_total_budget_includes_lookup_and_provider_result() {
        let start=tokio::time::Instant::now();
        let result=bounded_stored_read("unavailable",async {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            Ok(())
        }).await;
        assert_eq!(result,Err("unavailable"));
        assert!(start.elapsed()<=std::time::Duration::from_secs(4));
    }
    #[tokio::test]
    async fn gap_persistence_failure_is_not_success() {
        let root=tempfile::tempdir().unwrap();
        let (tx,rx)=mpsc::channel(1);
        let (_stop_tx,stop_rx)=oneshot::channel();
        let (sink,_sink_rx)=mpsc::channel(1);
        tx.send(UpdatesLike::MalformedUpdates).await.unwrap();
        assert_eq!(verified_updates_with_gap(Ok(()),rx,stop_rx,sink,Some((root.path().join("missing"),"telegram:123".into())),false).await,Err("gap persistence failed"));
    }
    #[test]
    fn gap_is_account_scoped_and_storage_errors_are_not_healthy() {
        let root=tempfile::tempdir().unwrap();
        crate::incoming::record_gap(root.path(),"telegram:123").unwrap();
        assert_eq!(crate::incoming::gap_state(root.path(),"telegram:123").unwrap(),crate::incoming::GapState::Incomplete);
        assert_eq!(crate::incoming::gap_state(root.path(),"telegram:456").unwrap(),crate::incoming::GapState::Uninitialized);
        assert!(crate::incoming::gap_state(&root.path().join("missing"),"telegram:123").is_err());
    }
    #[tokio::test]
    async fn verified_receiver_handoff_and_gap() {
        let (tx, rx) = mpsc::channel(2);
        let (stop_tx, stop_rx) = oneshot::channel();
        let (sink_tx, mut sink_rx) = mpsc::channel(2);
        let task = tokio::spawn(verified_updates(Ok(()), rx, stop_rx, sink_tx));
        tx.send(UpdatesLike::Updates(e::Updates::Updates(t::Updates {
            updates: vec![], users: vec![], chats: vec![], date: 1, seq: 1,
        }))).await.unwrap();
        assert!(matches!(sink_rx.recv().await, Some(UpdateEvent::Batch(_))));
        tx.send(UpdatesLike::ConnectionClosed).await.unwrap();
        assert!(matches!(sink_rx.recv().await, Some(UpdateEvent::Gap)));
        assert_eq!(task.await.unwrap(), Err("update gap"));
        drop(stop_tx);
    }
    #[tokio::test]
    async fn malformed_updates_surface_gap() {
        let (tx, rx) = mpsc::channel(1);
        let (_stop_tx, stop_rx) = oneshot::channel();
        let (sink_tx, mut sink_rx) = mpsc::channel(1);
        tx.send(UpdatesLike::MalformedUpdates).await.unwrap();
        assert_eq!(verified_updates(Ok(()), rx, stop_rx, sink_tx).await, Err("update gap"));
        assert!(matches!(sink_rx.recv().await, Some(UpdateEvent::Gap)));
    }
    #[tokio::test]
    async fn failed_verification_and_shutdown_never_deliver() {
        for verified in [false, true] {
            let (tx, rx) = mpsc::channel(1);
            let (stop_tx, stop_rx) = oneshot::channel();
            let (sink_tx, mut sink_rx) = mpsc::channel(1);
            if verified { stop_tx.send(()).unwrap(); } else { drop(stop_tx); }
            let status = if verified { Ok(()) } else { Err("verification failed") };
            assert!(verified_updates(status, rx, stop_rx, sink_tx).await.is_err());
            assert!(sink_rx.recv().await.is_none());
            assert!(tx.is_closed());
        }
    }
}

pub enum Command {
    WatchdogProbe(tokio::time::Instant,oneshot::Sender<crate::watchdog::Observation>),
    History(Scope,i32,oneshot::Sender<Result<serde_json::Value,&'static str>>),
    Read(Scope,i32,oneshot::Sender<Result<serde_json::Value,&'static str>>),
    ReadStored(PathBuf,String,String,String,oneshot::Sender<Result<serde_json::Value,&'static str>>),
    HistoryStored(PathBuf,String,String,String,oneshot::Sender<Result<serde_json::Value,&'static str>>),
    HistoryPageStored(PathBuf,String,crate::history_page::PageRequest,oneshot::Sender<Result<serde_json::Value,&'static str>>),
    ResolveUsername(String,String,oneshot::Sender<Result<serde_json::Value,&'static str>>),
    DownloadStored(PathBuf,String,String,String,usize,oneshot::Sender<Result<serde_json::Value,&'static str>>),
    ReactStored(PathBuf,String,String,String,String,oneshot::Sender<Result<(),&'static str>>),
    ButtonClickStored(PathBuf,String,String,String,u32,u32,String,Vec<u8>,oneshot::Sender<Result<String,&'static str>>),
    ButtonPrepareStored(PathBuf,String,String,String,u32,u32,String,oneshot::Sender<Result<Vec<u8>,&'static str>>),
    InlineButtons(crate::store::Config,crate::inline_buttons::Binding,String,serde_json::Value,oneshot::Sender<Result<serde_json::Value,&'static str>>),
    DraftStored(PathBuf,String,String,String,String,i64,serde_json::Value,oneshot::Sender<Result<String,&'static str>>),
    Post(crate::store::Config,serde_json::Value,oneshot::Sender<Result<serde_json::Value,&'static str>>),
    ReadAckStored(crate::store::Config,serde_json::Value,oneshot::Sender<Result<serde_json::Value,&'static str>>),
    TypingStored(crate::store::Config,String,serde_json::Value,oneshot::Sender<Result<serde_json::Value,&'static str>>),
    GroupCreate(crate::store::Config,serde_json::Value,oneshot::Sender<Result<serde_json::Value,crate::group_create::GroupCreateError>>),
    ForumTopics(crate::store::Config,&'static str,serde_json::Value,oneshot::Sender<Result<serde_json::Value,crate::forum_topics::TopicError>>),
    Stop(oneshot::Sender<()>),
}

pub async fn serve<I:Invoker,S:grammers_session::Session>(invoker:I, expected:i64, guard:&OwnershipGuard, session:Option<Arc<S>>, requests:mpsc::Receiver<Command>, ready:oneshot::Sender<Result<(),&'static str>>, updates:mpsc::Receiver<grammers_session::updates::UpdatesLike>, sink:Option<mpsc::Sender<UpdateEvent>>, library:Option<grammers_client::Client>) -> Result<(), &'static str> {
    serve_with_gap(invoker,expected,guard,session,requests,ready,updates,sink,library).await
}
pub async fn serve_with_gap<I:Invoker,S:grammers_session::Session>(invoker:I, expected:i64, guard:&OwnershipGuard, session:Option<Arc<S>>, mut requests:mpsc::Receiver<Command>, ready:oneshot::Sender<Result<(),&'static str>>, updates:mpsc::Receiver<grammers_session::updates::UpdatesLike>, sink:Option<mpsc::Sender<UpdateEvent>>, library:Option<grammers_client::Client>) -> Result<(), &'static str> {
    serve_inner(invoker,expected,guard,session,requests,ready,updates,sink,None,library).await
}
pub(crate) async fn serve_inner<I:Invoker,S:grammers_session::Session>(invoker:I, expected:i64, guard:&OwnershipGuard, session:Option<Arc<S>>, mut requests:mpsc::Receiver<Command>, ready:oneshot::Sender<Result<(),&'static str>>, updates:mpsc::Receiver<grammers_session::updates::UpdatesLike>, sink:Option<mpsc::Sender<UpdateEvent>>, mut consumer:Option<oneshot::Receiver<Result<(), &'static str>>>, library:Option<grammers_client::Client>) -> Result<(), &'static str> {
    let status = if guard.matches(expected) { crate::verify::remote(&invoker,expected).await } else { Err("ownership identity mismatch") };
    if let Err(error)=status { let _=ready.send(Err(error)); return Err(error); }
    let gap=if sink.is_some() {
        let root=guard.directory().to_path_buf();
        let account=format!("telegram:{expected}");
        if crate::incoming::record_gap(&root,&account).is_err() {
            let _=ready.send(Err("gap persistence failed"));
            return Err("gap persistence failed");
        }
        Some((root,account))
    } else { None };
    if ready.send(Ok(())).is_err() { return Err("readiness receiver closed"); }
    let (stop_tx, stop_rx) = oneshot::channel();
    let handoff = async move {
        match sink {
            Some(sink) => verified_updates_with_gap(Ok(()), updates, stop_rx, sink, gap, true).await,
            None => { let _updates = updates; std::future::pending().await }
        }
    };
    let mut handoff=Some(Box::pin(handoff));
    loop {
        let command = tokio::select! { biased;
            command = requests.recv() => match command { Some(command) => command, None => return Ok(()) },
            result = async { handoff.as_mut().unwrap().await } => return result,
            result = async { consumer.as_mut().unwrap().await }, if consumer.is_some() => return result.map_err(|_| "consumer failed")?.and(Err("consumer stopped")),
        };
        match command {
            Command::WatchdogProbe(deadline,reply) => {
                // Never execute an expired/cancelled health request later.
                if !reply.is_closed() && tokio::time::Instant::now() < deadline {
                    let observation=crate::watchdog::probe(&invoker,expected,guard.matches(expected),deadline).await;
                    let _=reply.send(observation);
                }
            }
            Command::History(scope,limit,reply) => {
                let result = if guard.matches(expected) && scope.account_ref==format!("telegram:{expected}") {
                    provider::history(&invoker,&scope,&scope.account_ref,limit).await.map_err(|_| "read unavailable")
                } else { Err("scope forbidden") };
                let _=reply.send(result);
            }
            Command::Read(scope,id,reply) => {
                let result=if guard.matches(expected) && scope.account_ref==format!("telegram:{expected}") {
                    provider::read(&invoker,&scope,&scope.account_ref,id).await.map_err(|_| "read unavailable")
                } else { Err("scope forbidden") };
                let _=reply.send(result);
            }
            Command::ReadStored(db,user,account,id,reply) => {
                let result=bounded_stored_read("read unavailable",async {
                    if !guard.matches(expected) || account!=format!("telegram:{expected}") { return Err("scope forbidden"); }
                    let config=crate::store::Config { user,account:account.clone(),db:db.to_string_lossy().into_owned(),token_file:String::new() };
                    let reference=config.scoped_message(&id).map_err(|_| "read unavailable")?.ok_or("scope forbidden")?;
                    let peer=read_message_peer(library.as_ref(),&invoker,session.as_ref().ok_or("session unavailable")?.as_ref(),&reference).await?;
                    let prefix=format!("{}|{}:",account,reference.peer_id);
                    let raw=reference.message_id.strip_prefix(&prefix).unwrap_or(&reference.message_id);
                    let message_id=raw.parse::<i32>().ok().filter(|id| *id>0).ok_or("scope forbidden")?;
                    let scope=Scope { account_ref:account, peer:peer.id.into(), input_peer:peer.into() };
                    provider::read(&invoker,&scope,&scope.account_ref,message_id).await.map_err(|_| "read unavailable")
                }).await;
                let _=reply.send(result);
            }
            Command::ResolveUsername(account,name,reply) => {
                let result = if guard.matches(expected) && account==format!("telegram:{expected}") {
                    match session.as_ref() {
                        Some(session)=>crate::contact_resolve::resolve(&invoker,session.as_ref(),&name).await,
                        None=>Err("unavailable"),
                    }
                } else { Err("forbidden") };
                let _=reply.send(result);
            }
            Command::HistoryStored(db,user,account,id,reply) => {
                let result=bounded_stored_read("read unavailable",async {
                    if !guard.matches(expected) || account!=format!("telegram:{expected}") { return Err("scope forbidden"); }
                    let config=crate::store::Config { user,account:account.clone(),db:db.to_string_lossy().into_owned(),token_file:String::new() };
                    let reference=config.scoped_conversation(&id).map_err(|_| "read unavailable")?.ok_or("scope forbidden")?;
                    let peer=read_message_peer(library.as_ref(),&invoker,session.as_ref().ok_or("session unavailable")?.as_ref(),&reference).await?;
                    let scope=Scope { account_ref:account,peer:peer.id.into(),input_peer:peer.into() };
                    provider::history(&invoker,&scope,&scope.account_ref,50).await.map_err(|_| "read unavailable")
                }).await;
                let _=reply.send(result);
            }
            Command::HistoryPageStored(db,user,request,reply) => {
                let result=bounded_stored_read("unavailable",async {
                    if !guard.matches(expected) || request.account != format!("telegram:{expected}") {
                        return Err("forbidden");
                    }
                    let config=crate::store::Config { user,account:request.account.clone(),db:db.to_string_lossy().into_owned(),token_file:String::new() };
                    let reference=config.scoped_conversation(&request.conversation)
                        .map_err(|_| "unavailable")?.ok_or("forbidden")?;
                    if reference.peer_id != request.peer { return Err("forbidden"); }
                    let peer=read_message_peer(library.as_ref(),&invoker,session.as_ref().ok_or("unavailable")?.as_ref(),&reference)
                        .await.map_err(|_| "unavailable")?;
                    let scope=Scope { account_ref:request.account.clone(), peer:peer.id.into(), input_peer:peer.into() };
                    crate::history_page::fetch(&invoker,&scope,&request).await
                }).await;
                let _=reply.send(result);
            }
            Command::DownloadStored(db,user,account,id,index,reply) => {
                let result=async {
                    if !guard.matches(expected) || account!=format!("telegram:{expected}") || index!=0 { return Err("scope forbidden"); }
                    let config=crate::store::Config { user,account:account.clone(),db:db.to_string_lossy().into_owned(),token_file:String::new() };
                    let reference=config.scoped_message(&id).map_err(|_| "read unavailable")?.ok_or("scope forbidden")?;
                    let stored=config.read(&serde_json::json!({"message_id":id})).map_err(|_| "read unavailable")?;
                    let attachment=stored["message"]["attachments"].as_array().and_then(|a| a.iter().find(|a| a["idx"]==0 && matches!(a["kind"].as_str(),Some("document"|"photo"|"video"|"voice")))).ok_or("scope forbidden")?;
                    let legacy_size=attachment["size"].is_null();
                    if !legacy_size && attachment["size"].as_u64().is_none_or(|size| size>20 * 1_048_576) { return Err("scope forbidden"); }
                    let peer=message_peer(library.as_ref(),&invoker,session.as_ref().ok_or("session unavailable")?.as_ref(),&reference).await?;
                    let prefix=format!("{}|{}:",account,reference.peer_id);
                    let legacy=format!("{}:",reference.peer_id);
                    let raw=reference.message_id.strip_prefix(&prefix).or_else(|| reference.message_id.strip_prefix(&legacy)).unwrap_or(&reference.message_id);
                    let message_id=raw.parse::<i32>().ok().filter(|id| *id>0).ok_or("scope forbidden")?;
                    let scope=Scope { account_ref:account,peer:peer.id.into(),input_peer:peer.into() };
                    let message=provider::fetch(&invoker,&scope,&scope.account_ref,message_id).await.map_err(|_| "read unavailable")?;
                    let grammers_tl_types::enums::Message::Message(ref item)=message else { return Err("scope forbidden") };
                    let media_matches=matches!((&item.media,attachment["kind"].as_str()),
                        (Some(grammers_tl_types::enums::MessageMedia::Photo(_)),Some("photo")) |
                        (Some(grammers_tl_types::enums::MessageMedia::Document(_)),Some("document"|"video"|"voice")));
                    if !media_matches { return Err("scope forbidden"); }
                    let data=provider::download(&invoker,&scope,&scope.account_ref,&message,index).await.map_err(|_| "read unavailable")?;
                    if data["mimeType"]!=attachment["content_type"] || (!legacy_size && (data["filename"]!=attachment["filename"] || data["bytes"]!=attachment["size"])) { return Err("scope forbidden"); }
                    Ok(data)
                }.await;
                let _=reply.send(result);
            }
            Command::ReactStored(db,user,account,id,emoji,reply) => {
                let result=async {
                    if !guard.matches(expected) || account!=format!("telegram:{expected}") { return Err("scope forbidden"); }
                    let config=crate::store::Config { user,account:account.clone(),db:db.to_string_lossy().into_owned(),token_file:String::new() };
                    let reference=config.scoped_message(&id).map_err(|_| "scope unavailable")?.ok_or("scope forbidden")?;
                    let peer=read_message_peer(library.as_ref(),&invoker,session.as_ref().ok_or("session unavailable")?.as_ref(),&reference).await?;
                    let prefix=format!("{}|{}:",account,reference.peer_id); let legacy=format!("{}:",reference.peer_id);
                    let raw=id.strip_prefix(&prefix).or_else(||id.strip_prefix(&legacy)).ok_or("scope forbidden")?;
                    let message_id=raw.parse::<i32>().ok().filter(|v| *v>0).ok_or("scope forbidden")?;
                    let scope=Scope { account_ref:account,peer:grammers_tl_types::enums::Peer::Channel(grammers_tl_types::types::PeerChannel { channel_id:peer.id.bare_id_unchecked() }),input_peer:peer.into() };
                    let selected=|message:grammers_tl_types::enums::Message| -> Result<Vec<grammers_tl_types::enums::Reaction>,&'static str> {
                        use grammers_tl_types::enums as e;
                        let e::Message::Message(message)=message else { return Err("unknown") };
                        let Some(e::MessageReactions::Reactions(state))=message.reactions else { return Err("unknown") };
                        if state.min || state.reactions_as_tags { return Err("unknown") }
                        let mut chosen=Vec::new();
                        for e::ReactionCount::Count(item) in state.results { if let Some(order)=item.chosen_order { if order<0 { return Err("unknown") } chosen.push((order,item.reaction)); } }
                        chosen.sort_by_key(|x| x.0);
                        if chosen.iter().enumerate().any(|(i,(order,_))| *order!=i as i32) { return Err("unknown") }
                        Ok(chosen.into_iter().map(|(_,reaction)|reaction).collect())
                    };
                    let before=provider::fetch(&invoker,&scope,&scope.account_ref,message_id).await.map_err(|_| "unknown")?;
                    let mut desired=selected(before)?;
                    let wanted=grammers_tl_types::enums::Reaction::Emoji(grammers_tl_types::types::ReactionEmoji { emoticon:emoji });
                    if !desired.contains(&wanted) {
                        desired.push(wanted);
                        invoker.invoke(&grammers_tl_types::functions::messages::SendReaction { big:false,add_to_recent:false,peer:scope.input_peer.clone(),msg_id:message_id,reaction:Some(desired.clone()) }).await.map_err(|_| "unknown")?;
                    }
                    let after=provider::fetch(&invoker,&scope,&scope.account_ref,message_id).await.map_err(|_| "unknown")?;
                    if selected(after)?!=desired { return Err("unknown") }
                    Ok(())
                }.await;
                let _=reply.send(result);
            }
            Command::ButtonClickStored(db,user,account,id,row,column,text,data,reply) => {
                let result=async {
                    let config=crate::store::Config {user,account:account.clone(),db:db.to_string_lossy().into_owned(),token_file:String::new()};
                    let (scope,peer_id,message_id,actual)=read_stored_button(&invoker,library.as_ref(),session.as_deref(),guard,expected,&config,&id,row,column,&text).await?;
                    if actual!=data { return Err("scope forbidden") }
                    invoker.invoke(&callback_answer_request(scope.input_peer,message_id,actual)).await.map_err(|_|"unknown")?;
                    Ok(format!("telegram-button:{account}:{peer_id}:{message_id}:{row}:{column}"))
                }.await;
                let _=reply.send(result);
            }
            Command::ButtonPrepareStored(db,user,account,id,row,column,text,reply) => {
                let config=crate::store::Config {user,account,db:db.to_string_lossy().into_owned(),token_file:String::new()};
                let result=read_stored_button(&invoker,library.as_ref(),session.as_deref(),guard,expected,&config,&id,row,column,&text).await.map(|(_,_,_,data)|data);
                let _=reply.send(result);
            }
            Command::ReadAckStored(config,input,reply) => {
                let result=async {
                    if !guard.matches(expected) || config.account!=format!("telegram:{expected}") {
                        return Err("forbidden");
                    }
                    let intent=crate::read_ack::Intent::load(&config,&input)?;
                    let peer=read_message_peer(library.as_ref(),&invoker,
                        session.as_ref().ok_or("unavailable")?.as_ref(),&intent.reference)
                        .await.map_err(|_|"unavailable")?;
                    let scope=Scope {account_ref:config.account.clone(),peer:peer.id.into(),input_peer:peer.into()};
                    intent.execute(&invoker,&scope).await
                }.await;
                let _=reply.send(result);
            }
            // Source-ready actor operation. HTTP/capability registration is
            // intentionally deferred until native conformance is compiled.
            Command::TypingStored(config,request_id,input,reply) => {
                let result=async {
                    if !guard.matches(expected) || config.account!=format!("telegram:{expected}") {
                        return Err("forbidden");
                    }
                    let intent=crate::typing::Intent::load(&config,&request_id,&input)?;
                    let peer=read_message_peer(library.as_ref(),&invoker,
                        session.as_ref().ok_or("unavailable")?.as_ref(),&intent.reference)
                        .await.map_err(|_|"unavailable")?;
                    let scope=Scope {account_ref:config.account.clone(),peer:peer.id.into(),input_peer:peer.into()};
                    intent.execute(&invoker,&scope).await
                }.await;
                let _=reply.send(result);
            }
            Command::GroupCreate(config,input,reply) => {
                let result=async {
                    if !guard.matches(expected) || config.account!=format!("telegram:{expected}") { return Err("forbidden".into()) }
                    let session=session.as_ref().ok_or("unavailable")?;
                    tokio::time::timeout(std::time::Duration::from_secs(45),
                        crate::group_create::execute(&invoker,session.as_ref(),&config,expected,&input))
                        .await.map_err(|_| "unknown")?
                }.await;
                let _=reply.send(result);
            }
            Command::ForumTopics(config,operation,input,reply) => {
                let result=async {
                    use crate::forum_topics::TopicError;
                    if !guard.matches(expected) || config.account!=format!("telegram:{expected}") { return Err(TopicError::from("forbidden")) }
                    let chat=input["conversation_id"].as_str().ok_or("invalid_request")?;
                    let reference=config.scoped_conversation(chat).map_err(|_| "unavailable")?.ok_or("not_found")?;
                    crate::forum_topics::channel_peer(&reference.peer_id)?;
                    let session=session.as_ref().ok_or("unavailable")?;
                    let peer=message_peer(library.as_ref(),&invoker,session.as_ref(),&reference).await.map_err(|_| "unavailable")?;
                    let channel=crate::forum_topics::input_channel(peer)?;
                    // A create past its claim may have reached Telegram: never report it as not sent.
                    tokio::time::timeout(std::time::Duration::from_secs(45),
                        crate::forum_topics::run(&invoker,&config,operation,&channel,&input))
                        .await.map_err(|_| TopicError::from(if operation=="forum_topics.create" {"unknown"} else {"unavailable"}))?
                }.await;
                let _=reply.send(result);
            }
            Command::Post(config,input,reply) => {
                let result=async {
                    if !guard.matches(expected) || config.account!=format!("telegram:{expected}") { return Err("forbidden") }
                    let chat=input["conversation_id"].as_str().ok_or("invalid_request")?;
                    let reference=config.scoped_conversation(chat).map_err(|_| "unknown")?.ok_or("forbidden")?;
                    if input["peer_ref"]!=reference.peer_id { return Err("forbidden") }
                    let peer=if reference.peer_id==expected.to_string() {
                        grammers_tl_types::enums::InputPeer::PeerSelf
                    } else {
                        send_peer(library.as_ref(),&invoker,session.as_ref().ok_or("not_submitted")?.as_ref(),&reference).await?.into()
                    };
                    crate::scheduled::execute(&invoker,library.as_ref(),peer,&config,guard,input).await
                }.await;
                let _=reply.send(result);
            }
            Command::InlineButtons(config,binding,id,input,reply) => {
                let result = match session.as_ref() {
                    Some(session) if guard.matches(expected) =>
                        crate::inline_buttons::execute(&invoker,session.as_ref(),library.as_ref(),expected,
                            &config,binding,&id,&input).await,
                    _ => Err("forbidden"),
                };
                let _ = reply.send(result);
            }
            Command::DraftStored(db,user,account,chat,text,random,anchor,reply) => {
                let result=async {
                    // Every refusal before SendMessage is a known non-delivery.
                    if !guard.matches(expected) || account!=format!("telegram:{expected}") { return Err("not_submitted") }
                    let config=crate::store::Config { user,account:account.clone(),db:db.to_string_lossy().into_owned(),token_file:String::new() };
                    let reference=config.scoped_conversation(&chat).map_err(|_| "not_submitted")?.ok_or("not_submitted")?;
                    let peer=send_peer(library.as_ref(),&invoker,session.as_ref().ok_or("not_submitted")?.as_ref(),&reference).await?;
                    let reply_to=if anchor.is_null() {None} else {
                        let message_ref=anchor["message_ref"].as_str().ok_or("not_submitted")?;
                        let expected=anchor["expected_text"].as_str().ok_or("not_submitted")?;
                        let scoped_message=format!("{}|{}:{}",account,reference.peer_id,message_ref);
                        let quoted=config.scoped_message(&scoped_message).map_err(|_|"not_submitted")?.ok_or("not_submitted")?;
                        if quoted.conversation_id!=chat || quoted.peer_id!=reference.peer_id { return Err("not_submitted") }
                        let quoted_peer=read_message_peer(library.as_ref(),&invoker,session.as_ref().ok_or("not_submitted")?.as_ref(),&quoted).await.map_err(|_|"not_submitted")?;
                        let quoted_id=stored_message_id(&quoted.message_id,&account,&quoted.peer_id).ok_or("not_submitted")?;
                        let quoted_scope=Scope {account_ref:account.clone(),peer:quoted_peer.id.into(),input_peer:quoted_peer.into()};
                        let quoted_message=provider::fetch(&invoker,&quoted_scope,&quoted_scope.account_ref,quoted_id).await.map_err(|_|"not_submitted")?;
                        if !quoted_message_matches(&quoted_message,expected) { return Err("reply_anchor_mismatch") }
                        let top_id=if anchor["thread_ref"].is_null() {None} else {
                            let thread_ref=anchor["thread_ref"].as_str().ok_or("not_submitted")?;
                            if quoted.provider_thread_id.as_deref()!=Some(thread_ref) { return Err("not_submitted") }
                            Some(thread_ref.parse::<i32>().ok().filter(|id|*id>0).ok_or("not_submitted")?)
                        };
                        Some(reply_to_message(quoted_id,top_id))
                    };
                    let updates=invoker.invoke(&grammers_tl_types::functions::messages::SendMessage { no_webpage:true,silent:false,background:false,clear_draft:false,noforwards:false,update_stickersets_order:false,invert_media:false,allow_paid_floodskip:false,peer:peer.into(),reply_to,message:text,random_id:random,reply_markup:None,entities:None,schedule_date:None,schedule_repeat_period:None,send_as:None,quick_reply_shortcut:None,effect:None,allow_paid_stars:None,suggested_post:None,rich_message:None }).await.map_err(|_| "unknown")?;
                    let list=match updates {
                        grammers_tl_types::enums::Updates::UpdateShortSentMessage(v) if v.out && v.id>0 => return Ok(v.id.to_string()),
                        grammers_tl_types::enums::Updates::Updates(v)=>v.updates,
                        grammers_tl_types::enums::Updates::Combined(v)=>v.updates,
                        _=>return Err("unknown")
                    };
                    let ids:Vec<_>=list.into_iter().filter_map(|v| if let grammers_tl_types::enums::Update::MessageId(v)=v { (v.random_id==random && v.id>0).then_some(v.id) } else { None }).collect();
                    if ids.len()!=1 { return Err("unknown") } Ok(ids[0].to_string())
                }.await;
                let _=reply.send(result);
            }
            Command::Stop(reply) => {
                if consumer.is_some() {
                    let _=stop_tx.send(());
                    handoff.as_mut().unwrap().await?;
                }
                drop(handoff.take());
                if let Some(consumer)=consumer { consumer.await.map_err(|_| "consumer failed")??; }
                let _=reply.send(()); return Ok(())
            }
        }
    }
}

pub struct SyntheticRunner { requests:mpsc::Sender<Command>, fence:Arc<OwnershipGuard> }
impl SyntheticRunner {
    pub fn generation_fence(&self)->Arc<OwnershipGuard> { self.fence.clone() }
    pub(crate) fn actor_finished(&self)->bool { self.requests.is_closed() }
    pub(crate) fn watchdog_requests(&self)->mpsc::Sender<Command> { self.requests.clone() }
    pub async fn draft_stored(&self,db:&std::path::Path,user:&str,account:&str,chat:&str,text:&str,random:i64,anchor:serde_json::Value)->Result<String,&'static str> {
        request_draft(&self.requests,db,user,account,chat,text,random,anchor).await
    }
    pub async fn react_stored(&self,db:&std::path::Path,user:&str,account:&str,id:&str,emoji:&str)->Result<(),&'static str> { request_react(&self.requests,db,user,account,id,emoji).await }
    pub async fn button_prepare_stored(&self,db:&std::path::Path,user:&str,account:&str,id:&str,row:u32,column:u32,text:&str)->Result<Vec<u8>,&'static str> {
        request_button_prepare(&self.requests,db,user,account,id,row,column,text).await
    }
    pub async fn button_click_stored(&self,db:&std::path::Path,user:&str,account:&str,id:&str,row:u32,column:u32,text:&str,data:Vec<u8>)->Result<String,&'static str> {
        request_button_click(&self.requests,db,user,account,id,row,column,text,data).await
    }
    pub async fn download_stored(&self,db:&std::path::Path,user:&str,account:&str,id:&str,index:usize)->Result<serde_json::Value,&'static str> { request_download_stored(&self.requests,db,user,account,id,index).await }
    pub async fn history_stored(&self,db:&std::path::Path,user:&str,account:&str,id:&str)->Result<serde_json::Value,&'static str> { request_history_stored(&self.requests,db,user,account,id).await }
    pub(crate) async fn resolve_username(&self, account:&str, name:&str)->Result<serde_json::Value,&'static str> {
        request_resolve_username(&self.requests,account,name).await
    }
    pub(crate) async fn history_page(&self, db:&std::path::Path, user:&str, request:crate::history_page::PageRequest)->Result<serde_json::Value,&'static str> {
        request_history_page(&self.requests, db, user, request).await
    }
    pub async fn read_stored(&self,db:&std::path::Path,user:&str,account:&str,id:&str)->Result<serde_json::Value,&'static str> { request_stored(&self.requests,db,user,account,id).await }
    pub async fn read(&self,scope:Scope,id:i32)->Result<serde_json::Value,&'static str> { request_read(&self.requests,scope,id).await }
    pub async fn history(&self,scope:Scope,limit:i32)->Result<serde_json::Value,&'static str> {
        request_history(&self.requests,scope,limit).await
    }
    pub async fn shutdown(&self)->Result<(),&'static str> {
        let (tx,rx)=oneshot::channel();
        self.requests.send(Command::Stop(tx)).await.map_err(|_| "runner closed")?;
        rx.await.map_err(|_| "runner closed")
    }
}

pub async fn request_draft(requests:&mpsc::Sender<Command>,db:&std::path::Path,user:&str,account:&str,chat:&str,text:&str,random:i64,anchor:serde_json::Value)->Result<String,&'static str> {
    let (tx,rx)=oneshot::channel();
    requests.send(Command::DraftStored(db.into(),user.into(),account.into(),chat.into(),text.into(),random,anchor,tx)).await.map_err(|_| "unknown")?;
    rx.await.map_err(|_| "unknown")?
}

fn stored_message_id(id:&str,account:&str,peer:&str)->Option<i32> {
    id.strip_prefix(&format!("{account}|{peer}:"))
        .or_else(||id.strip_prefix(&format!("{peer}:"))).unwrap_or(id)
        .parse::<i32>().ok().filter(|id|*id>0)
}
fn reply_to_message(message_id:i32,top_msg_id:Option<i32>)->grammers_tl_types::enums::InputReplyTo {
    use grammers_tl_types::{enums as e,types as t};
    e::InputReplyTo::Message(t::InputReplyToMessage {reply_to_msg_id:message_id,top_msg_id,reply_to_peer_id:None,
        quote_text:None,quote_entities:None,quote_offset:None,monoforum_peer_id:None,todo_item_id:None,poll_option:None})
}
// One shared authority/read boundary for prepare and the actual callback.
// It never invokes a callback or writes a claim. Effect code above re-reads
// it and compares the provider bytes before invoking the existing action.
async fn read_stored_button<I:Invoker,S:grammers_session::Session>(
    invoker:&I,library:Option<&grammers_client::Client>,session:Option<&S>,
    guard:&OwnershipGuard,expected:i64,config:&crate::store::Config,id:&str,
    row:u32,column:u32,text:&str,
)->Result<(Scope,String,i32,Vec<u8>),&'static str> {
    if !guard.matches(expected) || config.account!=format!("telegram:{expected}") { return Err("scope forbidden") }
    let conn=rusqlite::Connection::open_with_flags(&config.db,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_|"scope unavailable")?;
    let writable:bool=conn.query_row("SELECT enabled=1 AND can_reply=1 FROM provider_accounts WHERE user_id=?1 AND id=?2 AND provider='telegram'",rusqlite::params![config.user,config.account],|r|r.get(0)).unwrap_or(false);
    if !writable { return Err("forbidden") }
    let reference=config.scoped_message(id).map_err(|_|"scope unavailable")?.ok_or("scope forbidden")?;
    let peer=read_message_peer(library,invoker,session.ok_or("session unavailable")?,&reference).await?;
    let message_id=stored_message_id(&reference.message_id,&config.account,&reference.peer_id).ok_or("scope forbidden")?;
    let scope=Scope {account_ref:config.account.clone(),peer:peer.id.into(),input_peer:peer.into()};
    let message=provider::fetch(invoker,&scope,&scope.account_ref,message_id).await.map_err(|_|"unknown")?;
    let data=callback_button_data(&message,row,column,text).ok_or("scope forbidden")?;
    Ok((scope,reference.peer_id,message_id,data))
}
fn callback_button_data(message:&grammers_tl_types::enums::Message,row:u32,column:u32,text:&str)->Option<Vec<u8>> {
    use grammers_tl_types::enums as e;
    let e::Message::Message(message)=message else {return None};
    let Some(e::ReplyMarkup::ReplyInlineMarkup(markup))=&message.reply_markup else {return None};
    let e::KeyboardInlineButtonRow::Row(buttons)=markup.rows.get(row as usize)? else {return None};
    let e::KeyboardInlineButton::Button(button)=buttons.buttons.get(column as usize)? else {return None};
    if button.text!=text {return None}
    match &button.r#type {
        e::InlineButtonType::Callback(callback) if !callback.data.is_empty() && callback.data.len()<=64=>Some(callback.data.clone()),
        _=>None,
    }
}
fn callback_answer_request(peer:grammers_tl_types::enums::InputPeer,msg_id:i32,data:Vec<u8>)->grammers_tl_types::functions::messages::GetBotCallbackAnswer {
    grammers_tl_types::functions::messages::GetBotCallbackAnswer {game:false,peer,msg_id,data:Some(data),password:None}
}
// Compare exactly the text already projected by the history/provider boundary.
fn quoted_message_matches(message: &grammers_tl_types::enums::Message, expected: &str) -> bool {
    use grammers_tl_types::enums::Message;
    match message {
        Message::Message(item) => item.message == expected,
        Message::Service(item) => crate::incoming::service_body(&item.action) == expected,
        _ => false,
    }
}

#[cfg(test)]
mod action_request_tests {
    use super::*;

    #[test]
    fn service_quote_uses_the_same_exact_projected_body_as_history() {
        use grammers_tl_types::{enums as e, types as t};
        let service = e::Message::Service(t::MessageService {
            out:false, mentioned:false, media_unread:false, reactions_are_possible:false,
            silent:false, post:false, legacy:false, id:79, from_id:None,
            peer_id:e::Peer::User(t::PeerUser {user_id:1}), saved_peer_id:None,
            reply_to:None, date:100,
            action:e::MessageAction::ChatEditTitle(t::MessageActionChatEditTitle {title:"Fixture title".into()}),
            reactions:None, ttl_period:None,
        });
        assert!(quoted_message_matches(&service, "Название чата изменено: Fixture title"));
        assert!(!quoted_message_matches(&service, "Название чата изменено: Other title"));
    }

    #[test]
    fn reply_request_keeps_topic_anchor_and_callback_request_uses_exact_data() {
        use grammers_tl_types::enums as e;
        let e::InputReplyTo::Message(reply)=reply_to_message(73,Some(70)) else {panic!("message reply expected")};
        assert_eq!((reply.reply_to_msg_id,reply.top_msg_id),(73,Some(70)));
        let request=callback_answer_request(e::InputPeer::PeerSelf,73,b"callback".to_vec());
        assert_eq!(request.msg_id,73);
        assert_eq!(request.data,Some(b"callback".to_vec()));
        assert!(matches!(request.peer,e::InputPeer::PeerSelf));
    }
}
pub async fn request_react(requests:&mpsc::Sender<Command>,db:&std::path::Path,user:&str,account:&str,id:&str,emoji:&str)->Result<(),&'static str> {
    let (tx,rx)=oneshot::channel();
    requests.send(Command::ReactStored(db.into(),user.into(),account.into(),id.into(),emoji.into(),tx)).await.map_err(|_| "unknown")?;
    rx.await.map_err(|_| "unknown")?
}
pub async fn request_button_prepare(requests:&mpsc::Sender<Command>,db:&std::path::Path,user:&str,account:&str,id:&str,row:u32,column:u32,text:&str)->Result<Vec<u8>,&'static str> {
    let (tx,rx)=oneshot::channel();
    requests.send(Command::ButtonPrepareStored(db.into(),user.into(),account.into(),id.into(),row,column,text.into(),tx)).await.map_err(|_|"unavailable")?;
    rx.await.map_err(|_|"unavailable")?
}
pub async fn request_button_click(requests:&mpsc::Sender<Command>,db:&std::path::Path,user:&str,account:&str,id:&str,row:u32,column:u32,text:&str,data:Vec<u8>)->Result<String,&'static str> {
    let (tx,rx)=oneshot::channel();
    requests.send(Command::ButtonClickStored(db.into(),user.into(),account.into(),id.into(),row,column,text.into(),data,tx)).await.map_err(|_|"unknown")?;
    rx.await.map_err(|_|"unknown")?
}
pub async fn request_download_stored(requests:&mpsc::Sender<Command>,db:&std::path::Path,user:&str,account:&str,id:&str,index:usize)->Result<serde_json::Value,&'static str> {
    let (tx,rx)=oneshot::channel();
    requests.send(Command::DownloadStored(db.into(),user.into(),account.into(),id.into(),index,tx)).await.map_err(|_| "runner closed")?;
    rx.await.map_err(|_| "runner closed")?
}
pub async fn request_history_stored(requests:&mpsc::Sender<Command>,db:&std::path::Path,user:&str,account:&str,id:&str)->Result<serde_json::Value,&'static str> {
    let (tx,rx)=oneshot::channel();
    requests.send(Command::HistoryStored(db.into(),user.into(),account.into(),id.into(),tx)).await.map_err(|_| "runner closed")?;
    rx.await.map_err(|_| "runner closed")?
}
pub(crate) async fn request_resolve_username(requests:&mpsc::Sender<Command>,account:&str,name:&str)->Result<serde_json::Value,&'static str> {
    let (tx,rx)=oneshot::channel();
    requests.send(Command::ResolveUsername(account.into(),name.into(),tx)).await.map_err(|_| "unavailable")?;
    rx.await.map_err(|_| "unavailable")?
}
pub(crate) async fn request_history_page(requests:&mpsc::Sender<Command>, db:&std::path::Path, user:&str, request:crate::history_page::PageRequest)->Result<serde_json::Value,&'static str> {
    let (tx,rx)=oneshot::channel();
    requests.send(Command::HistoryPageStored(db.into(),user.into(),request,tx)).await.map_err(|_| "unavailable")?;
    rx.await.map_err(|_| "unavailable")?
}
pub async fn request_stored(requests:&mpsc::Sender<Command>,db:&std::path::Path,user:&str,account:&str,id:&str)->Result<serde_json::Value,&'static str> {
    let (tx,rx)=oneshot::channel();
    requests.send(Command::ReadStored(db.into(),user.into(),account.into(),id.into(),tx)).await.map_err(|_| "runner closed")?;
    rx.await.map_err(|_| "runner closed")?
}
pub async fn request_read(requests:&mpsc::Sender<Command>,scope:Scope,id:i32)->Result<serde_json::Value,&'static str> {
    let (tx,rx)=oneshot::channel();
    requests.send(Command::Read(scope,id,tx)).await.map_err(|_| "runner closed")?;
    rx.await.map_err(|_| "runner closed")?
}

pub async fn request_history(requests:&mpsc::Sender<Command>,scope:Scope,limit:i32)->Result<serde_json::Value,&'static str> {
    let (tx,rx)=oneshot::channel();
    requests.send(Command::History(scope,limit,tx)).await.map_err(|_| "runner closed")?;
    rx.await.map_err(|_| "runner closed")?
}


async fn message_peer<I:Invoker,S:grammers_session::Session>(library:Option<&grammers_client::Client>,invoker:&I,session:&S,reference:&crate::store::ScopedMessage)->Result<grammers_session::types::PeerRef,&'static str> {
    let id=reference.peer_id.parse::<i64>().ok().and_then(grammers_session::types::PeerId::from_bot_api_dialog_id).ok_or("scope forbidden")?;
    if id.kind()==grammers_session::types::PeerKind::Channel { return stored_peer(library,invoker,session,reference).await; }
    let info=session.peer(id).await.map_err(|_| "read unavailable")?.ok_or("read unavailable")?;
    Ok(grammers_session::types::PeerRef { id,auth:info.auth().ok_or("read unavailable")? })
}

const STORED_READ_BUDGET:std::time::Duration=std::time::Duration::from_secs(4);

/// Keep lookup plus native history inside the caller's existing five-second
/// HTTP deadline, leaving a margin for transport and projection.
async fn bounded_stored_read<T,F>(timeout_error:&'static str,operation:F)->Result<T,&'static str>
where F:std::future::Future<Output=Result<T,&'static str>> {
    tokio::time::timeout(STORED_READ_BUDGET,operation).await.map_err(|_| timeout_error)?
}

/// The peer of an approved send. Someone who wrote first can be missing from
/// the session cache, so the exact stored user is looked up in this account's
/// own dialogs and cached. Nothing has been sent when this fails.
pub(crate) async fn send_peer<I:Invoker,S:grammers_session::Session>(library:Option<&grammers_client::Client>,invoker:&I,session:&S,reference:&crate::store::ScopedMessage)->Result<grammers_session::types::PeerRef,&'static str> {
    use grammers_session::types::{PeerId,PeerInfo};
    let peer=read_message_peer(library,invoker,session,reference).await.map_err(|_| "not_submitted")?;
    if let Some(id)=peer.id.bare_id().filter(|id| PeerId::user(*id)==Some(peer.id)) {
        if session.peer(peer.id).await.ok().flatten().and_then(|info| info.auth()).is_none() {
            // A failed cache write only costs the next send another lookup.
            let _=session.cache_peer(PeerInfo::User { id,auth:Some(peer.auth),bot:None,is_self:None }).await;
        }
    }
    Ok(peer)
}

/// Recovers a verified stored direct peer from the account's own dialogs.
/// Reactions keep the cache-only admission of [`message_peer`].
async fn read_message_peer<I:Invoker,S:grammers_session::Session>(library:Option<&grammers_client::Client>,invoker:&I,session:&S,reference:&crate::store::ScopedMessage)->Result<grammers_session::types::PeerRef,&'static str> {
    let id=reference.peer_id.parse::<i64>().ok()
        .and_then(grammers_session::types::PeerId::from_bot_api_dialog_id).ok_or("scope forbidden")?;
    if id.kind()!=grammers_session::types::PeerKind::User {
        return message_peer(library,invoker,session,reference).await;
    }
    match session.peer(id).await.map_err(|_| "read unavailable")?.and_then(|info| info.auth()) {
        Some(auth)=>Ok(grammers_session::types::PeerRef { id,auth }),
        None=>tokio::time::timeout(STORED_READ_BUDGET,
            crate::history_page::resolve_stored_user(invoker,id))
            .await.map_err(|_| "read unavailable")?.map_err(|_| "read unavailable"),
    }
}

/// The channel peer for a stored read: with the concrete client the standard
/// [`grammers_client::Client::resolve_peer`] resolves and caches it; the
/// offline fixture invoker falls back to the equivalent explicit probing
/// (`channels.getChannels` plus the session peer cache).
async fn stored_peer<I:Invoker,S:grammers_session::Session>(library:Option<&grammers_client::Client>,invoker:&I,session:&S,reference:&crate::store::ScopedMessage)->Result<grammers_session::types::PeerRef,&'static str> {
    if let Some(client)=library {
        let id=reference.peer_id.parse::<i64>().ok().and_then(grammers_session::types::PeerId::from_bot_api_dialog_id).ok_or("scope forbidden")?;
        client.resolve_peer(grammers_session::types::PeerRef { id,auth:Default::default() }).await.map_err(|_| "read unavailable")?;
        crate::store::resolve_channel(session,reference).await.map_err(|_| "read unavailable")
    } else {
        crate::store::warm_channel(session,invoker,&reference.peer_id).await.map_err(|_| "read unavailable")
    }
}

pub async fn launch<I:Invoker+Send+'static>(invoker:I, expected:i64, guard:OwnershipGuard)->Result<SyntheticRunner,&'static str> {
    launch_inner(invoker,expected,Arc::new(guard),None::<Arc<grammers_session::storages::MemorySession>>).await
}
pub async fn launch_with_session<I:Invoker+Send+'static,S:grammers_session::Session+Send+Sync+'static>(invoker:I, expected:i64, guard:OwnershipGuard,session:Arc<S>)->Result<SyntheticRunner,&'static str> {
    launch_with_fence(invoker,expected,Arc::new(guard),session).await
}
/// The synthetic executable can retain its generation even when initial
/// verification fails, exactly like the native executable.
pub async fn launch_with_fence<I:Invoker+Send+'static,S:grammers_session::Session+Send+Sync+'static>(invoker:I,expected:i64,fence:Arc<OwnershipGuard>,session:Arc<S>)->Result<SyntheticRunner,&'static str> {
    launch_inner(invoker,expected,fence,Some(session)).await
}
async fn launch_inner<I:Invoker+Send+'static,S:grammers_session::Session+Send+Sync+'static>(invoker:I, expected:i64, fence:Arc<OwnershipGuard>,session:Option<Arc<S>>)->Result<SyntheticRunner,&'static str> {
    let (tx,rx)=mpsc::channel(8); let (ready,result)=oneshot::channel();
    let (_updates_tx, updates_rx) = mpsc::channel(1);
    let actor_fence=fence.clone();
    tokio::spawn(async move { let _=serve(invoker,expected,&actor_fence,session,rx,ready,updates_rx,None,None).await; });
    result.await.map_err(|_| "runner closed")??;
    Ok(SyntheticRunner { requests:tx, fence })
}
