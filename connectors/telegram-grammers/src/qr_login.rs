//! Telegram QR login loop exactly as the official clients run it.
//! Official sources (telegram-source-first): TL schema `auth.exportLoginToken`,
//! `auth.importLoginToken` (tdesktop `mtproto/scheme/api.tl`); client behavior
//! `tdesktop intro/intro_qr.cpp` (`tg://login?token=` + Base64Url) cross-checked
//! with `tweb SignQRCard.tsx` (padding stripped). The pinned grammers 0.11 layer
//! knows three token variants; newer `loginTokenWithRefresh` is not available on
//! this layer, so plain tokens are re-exported on a short fixed delay.

use grammers_tl_types::{enums as e, functions as f};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};

/// DC-aware export/import; the production exporter runs on the candidate client,
/// tests replace it with an in-memory script.
pub(crate) trait Exporter {
    async fn export(&self, api_id: i32, api_hash: &str) -> Result<e::auth::LoginToken, &'static str>;
    async fn import(&self, dc_id: i32, token: Vec<u8>) -> Result<e::auth::LoginToken, &'static str>;
}

pub(crate) fn login_url(token: &[u8]) -> String {
    use base64::Engine;
    format!("tg://login?token={}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token))
}

fn authorized_user(authorization: &e::auth::Authorization) -> Result<i64, &'static str> {
    match authorization {
        e::auth::Authorization::Authorization(v) => match &v.user {
            e::User::User(u) => Ok(u.id),
            _ => Err("identity mismatch"),
        },
        _ => Err("identity mismatch"),
    }
}

/// Drives the QR handshake: publishes the login URL for rendering, follows the
/// DC migration, and succeeds only for the expected account identity.
pub(crate) async fn login<E: Exporter>(exporter: &E, api_id: i32, api_hash: &str, expected: i64,
    published: Arc<Mutex<Option<String>>>, cancelled: Arc<AtomicBool>) -> Result<(), &'static str> {
    let mut carried = None;
    loop {
        if cancelled.load(Ordering::Relaxed) { return Err("enrollment cancelled"); }
        let token = match carried.take() {
            Some(token) => token,
            None => exporter.export(api_id, api_hash).await?,
        };
        match token {
            e::auth::LoginToken::Token(v) => {
                if published.lock().map(|mut slot| *slot = Some(login_url(&v.token))).is_err() { return Err("state unavailable"); }
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            }
            e::auth::LoginToken::MigrateTo(v) => carried = Some(exporter.import(v.dc_id, v.token).await?),
            e::auth::LoginToken::Success(v) => {
                return if authorized_user(&v.authorization)? == expected { Ok(()) } else { Err("identity mismatch") };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_tl_types::{types as t, Serializable, Deserializable};
    use std::collections::VecDeque;

    fn user(id: i64) -> e::User {
        let mut bytes = Vec::new();
        0xb1b8cc83u32.serialize(&mut bytes);
        (1i32 << 10).serialize(&mut bytes);
        0i32.serialize(&mut bytes);
        id.serialize(&mut bytes);
        e::User::from_bytes(&bytes).unwrap()
    }

    fn success(id: i64) -> e::auth::LoginToken {
        e::auth::LoginToken::Success(t::auth::LoginTokenSuccess { authorization: e::auth::Authorization::Authorization(t::auth::Authorization {
            setup_password_required: false, otherwise_relogin_days: None, tmp_sessions: None, future_auth_token: None, user: user(id),
        })})
    }

    struct Scripted {
        tokens: Mutex<VecDeque<e::auth::LoginToken>>,
        import_results: Mutex<VecDeque<e::auth::LoginToken>>,
        imports: Mutex<Vec<(i32, Vec<u8>)>>,
    }

    impl Exporter for Scripted {
        async fn export(&self, _: i32, _: &str) -> Result<e::auth::LoginToken, &'static str> {
            let mut tokens = self.tokens.lock().unwrap();
            if tokens.len() > 1 { tokens.pop_front().ok_or("script empty") } else { tokens.front().cloned().ok_or("script empty") }
        }
        async fn import(&self, dc_id: i32, token: Vec<u8>) -> Result<e::auth::LoginToken, &'static str> {
            self.imports.lock().unwrap().push((dc_id, token.clone()));
            self.import_results.lock().unwrap().pop_front().ok_or("script empty")
        }
    }

    fn url_for(token: &[u8]) -> String { login_url(token) }

    #[tokio::test(flavor = "current_thread")]
    async fn publishes_url_then_succeeds_for_expected_identity() {
        let exporter = Scripted {
            tokens: Mutex::new(VecDeque::from(vec![
                e::auth::LoginToken::Token(t::auth::LoginToken { expires: 0, token: vec![1, 2, 3] }),
                success(123),
            ])),
            import_results: Mutex::default(), imports: Mutex::default(),
        };
        let published = Arc::new(Mutex::new(None));
        let result = login(&exporter, 1, "hash", 123, Arc::clone(&published), Arc::new(AtomicBool::new(false)));
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), result).await.unwrap();
        assert_eq!(result, Ok(()));
        assert_eq!(published.lock().unwrap().as_deref(), Some(url_for(&[1, 2, 3]).as_str()));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn rejects_foreign_identity_and_follows_dc_migration() {
        let exporter = Scripted {
            tokens: Mutex::new(VecDeque::from(vec![
                e::auth::LoginToken::MigrateTo(t::auth::LoginTokenMigrateTo { dc_id: 2, token: vec![9] }),
            ])),
            import_results: Mutex::new(VecDeque::from(vec![success(999)])), imports: Mutex::default(),
        };
        let result = login(&exporter, 1, "hash", 123, Arc::new(Mutex::new(None)), Arc::new(AtomicBool::new(false)));
        assert_eq!(result.await, Err("identity mismatch"));
        assert_eq!(*exporter.imports.lock().unwrap(), vec![(2, vec![9])]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancellation_stops_the_loop_without_effects() {
        let exporter = Scripted {
            tokens: Mutex::new(VecDeque::from(vec![
                e::auth::LoginToken::Token(t::auth::LoginToken { expires: 0, token: vec![7] }),
            ])),
            import_results: Mutex::default(), imports: Mutex::default(),
        };
        let cancelled = Arc::new(AtomicBool::new(true));
        let result = login(&exporter, 1, "hash", 123, Arc::new(Mutex::new(None)), Arc::clone(&cancelled)).await;
        assert_eq!(result, Err("enrollment cancelled"));
    }
}
