use userio_telegram_grammers::enrollment::{Enrollment, GuardedEnrollment};
use userio_telegram_grammers::candidate::Candidate;

#[test]
fn pending_challenge_is_single_use_and_account_bound() {
    let mut pending = Enrollment::begin("account-a", 100, 60).unwrap();
    let challenge = pending.challenge();
    assert!(pending.answer("account-b", &challenge, 101).is_err());
    let other = Enrollment::begin("account-a", 100, 60).unwrap();
    assert!(pending.answer("account-a", &other.challenge(), 101).is_err());
    let answered = pending.answer("account-a", &challenge, 101).unwrap();
    assert_eq!(answered.account(), "account-a");
    assert!(pending.answer("account-a", &challenge, 102).is_err());
}

#[tokio::test(flavor="current_thread")]
async fn candidate_remains_owned_until_answered_flow_is_dropped() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let account = "telegram:123";
    let mut pending = GuardedEnrollment::begin(root.path(), account, 100, 60).await.unwrap();
    let challenge = pending.challenge();
    assert!(Candidate::create(root.path(), account).await.is_err());
    assert!(pending.answer("telegram:456", &challenge, 101).is_err());
    let other = Enrollment::begin(account, 100, 60).unwrap();
    assert!(pending.answer(account, &other.challenge(), 101).is_err());
    assert!(Candidate::create(root.path(), account).await.is_err());
    let answered = pending.answer(account, &challenge, 102).unwrap();
    assert!(Candidate::create(root.path(), account).await.is_err());
    drop(answered);
    assert!(Candidate::create(root.path(), account).await.is_ok());
}

#[tokio::test(flavor="current_thread")]
async fn abandoned_flows_preserve_existing_confirmed_session() {
    use grammers_session::{Session, SessionData, storages::SqliteSession, types::PeerInfo};
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let account = "telegram:123";
    let hash: String = Sha256::digest(account.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    let path = root.path().join(format!("confirmed-{hash}.sqlite"));
    let session = SqliteSession::open(&path).await.unwrap();
    let data = SessionData::default();
    let mut dc = data.dc_options.get(&data.home_dc).unwrap().clone();
    dc.auth_key = Some([42; 256]);
    session.set_home_dc_id(data.home_dc).await.unwrap();
    session.set_dc_option(&dc).await.unwrap();
    session.cache_peer(PeerInfo::User { id:123, auth:None, bot:Some(false), is_self:Some(true) }).await.unwrap();
    drop(session);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let original = std::fs::read(&path).unwrap();
    let mut flow = GuardedEnrollment::begin(root.path(), account, 100, 60).await.unwrap();
    let challenge = flow.challenge();
    flow.cancel();
    assert!(flow.answer(account, &challenge, 101).is_err());
    assert!(Candidate::create(root.path(), account).await.is_ok());
    let mut expired = GuardedEnrollment::begin(root.path(), account, 100, 60).await.unwrap();
    let challenge = expired.challenge();
    assert!(expired.answer(account, &challenge, 160).is_err());
    assert!(Candidate::create(root.path(), account).await.is_ok());
    let mut flow = GuardedEnrollment::begin(root.path(), account, 100, 60).await.unwrap();
    let challenge = flow.challenge();
    let answered = flow.answer(account, &challenge, 101).unwrap();
    drop(answered);
    assert_eq!(std::fs::read(&path).unwrap(), original);
}

#[test]
fn expiry_and_cancellation_never_advance() {
    let mut expired = Enrollment::begin("account-a", 100, 60).unwrap();
    let challenge = expired.challenge();
    assert!(expired.answer("account-a", &challenge, 160).is_err());
    assert!(expired.answer("account-a", &challenge, 101).is_err());
    let mut cancelled = Enrollment::begin("account-a", 100, 60).unwrap();
    let challenge = cancelled.challenge();
    cancelled.cancel();
    assert!(cancelled.answer("account-a", &challenge, 101).is_err());
    assert!(Enrollment::begin("", 100, 60).is_err());
    assert!(Enrollment::begin("account-a", u64::MAX, 1).is_err());
}
