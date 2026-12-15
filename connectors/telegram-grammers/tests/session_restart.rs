use userio_telegram_grammers::native::PreparedClient;
use grammers_session::{Session, SessionData, storages::SqliteSession, types::{PeerInfo,UpdateState,UpdatesState}};
use std::os::unix::fs::PermissionsExt;

#[tokio::test(flavor="current_thread")]
async fn unconfirmed_and_wrong_account_never_replace_existing_session() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("session.sqlite");
    let profile = opentele2_core::api::ApiProfile { api_id:1, api_hash:"synthetic".into(), device_model:"test".into(), system_version:"test".into(), app_version:"test".into(), lang_code:"en".into(), system_lang_code:"en".into(), lang_pack:String::new() };
    assert!(PreparedClient::resume(&profile,root.path(),"telegram:123",&path).await.is_err());
    assert!(!path.exists());
    let session = SqliteSession::open(&path).await.unwrap();
    let data = SessionData::default();
    let mut dc = data.dc_options.get(&data.home_dc).unwrap().clone();
    dc.auth_key = Some([42u8;256]);
    session.set_home_dc_id(data.home_dc).await.unwrap();
    session.set_dc_option(&dc).await.unwrap();
    session.cache_peer(PeerInfo::User { id:123, auth:None, bot:Some(false), is_self:Some(true) }).await.unwrap();
    session.set_update_state(UpdateState::All(UpdatesState { pts:45,qts:2,date:1234,seq:3,channels:vec![] })).await.unwrap();
    drop(session);
    std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
    let original = std::fs::read(&path).unwrap();
    assert!(PreparedClient::resume(&profile,root.path(),"telegram:456",&path).await.is_err());
    assert_eq!(original,std::fs::read(&path).unwrap());
    std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(PreparedClient::resume(&profile,root.path(),"telegram:123",&path).await.is_err());
    std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
    let runner = PreparedClient::resume(&profile,root.path(),"telegram:123",&path).await.unwrap().start();
    assert!(PreparedClient::resume(&profile,root.path(),"telegram:123",&path).await.is_err());
    runner.shutdown().await.unwrap();
    PreparedClient::resume(&profile,root.path(),"telegram:123",&path).await.unwrap().start().shutdown().await.unwrap();
    let recovered = SqliteSession::open(&path).await.unwrap();
    assert_eq!(recovered.updates_state().await.unwrap().pts,45);
}
