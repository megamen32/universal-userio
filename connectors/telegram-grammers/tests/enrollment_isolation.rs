use grammers_session::{Session, SessionData, storages::SqliteSession, types::PeerInfo};
use sha2::{Digest, Sha256};
use std::os::unix::fs::PermissionsExt;
use userio_telegram_grammers::candidate::Candidate;

#[tokio::test(flavor="current_thread")]
async fn cancelled_candidate_preserves_existing_confirmed_session() {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let account = "telegram:123";
    let hash: String = Sha256::digest(account.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    let confirmed = root.path().join(format!("confirmed-{hash}.sqlite"));
    let session = SqliteSession::open(&confirmed).await.unwrap();
    let data = SessionData::default();
    let mut dc = data.dc_options.get(&data.home_dc).unwrap().clone();
    dc.auth_key = Some([42; 256]);
    session.set_home_dc_id(data.home_dc).await.unwrap();
    session.set_dc_option(&dc).await.unwrap();
    session.cache_peer(PeerInfo::User { id:123, auth:None, bot:Some(false), is_self:Some(true) }).await.unwrap();
    drop(session);
    std::fs::set_permissions(&confirmed, std::fs::Permissions::from_mode(0o600)).unwrap();
    let original = std::fs::read(&confirmed).unwrap();

    let occupied = root.path().join(format!("candidate-{hash}.sqlite"));
    std::fs::write(&occupied, b"occupied sentinel").unwrap();
    assert!(Candidate::create(root.path(), account).await.is_err());
    assert_eq!(std::fs::read(&occupied).unwrap(), b"occupied sentinel");
    assert_eq!(std::fs::read(&confirmed).unwrap(), original);
    std::fs::remove_file(&occupied).unwrap();

    let candidate = Candidate::create(root.path(), account).await.unwrap();
    assert!(Candidate::create(root.path(), account).await.is_err());
    drop(candidate); // Cancel before verification or publication.
    assert!(!occupied.exists());
    let reopened = std::fs::File::open(&confirmed).unwrap();
    use std::io::Read;
    let mut after = Vec::new();
    reopened.take(u64::MAX).read_to_end(&mut after).unwrap();
    assert_eq!(after, original);
    let retried = Candidate::create(root.path(), account).await.unwrap();
    drop(retried);
    assert_eq!(std::fs::read(&confirmed).unwrap(), original);
}
