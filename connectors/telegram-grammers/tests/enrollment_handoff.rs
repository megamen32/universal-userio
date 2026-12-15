use userio_telegram_grammers::enrollment::Enrollment;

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
