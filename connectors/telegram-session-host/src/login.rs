//! The login service that signs a person's own account in (`tsh-login`). A login is named by its
//! link, so it can be found again after a restart of this process. Its QR text and the password
//! only pass through memory: nothing here is stored or logged.
use super::*;

const QUICK: Duration = Duration::from_secs(8);
/// The page waits for 20 seconds; Telegram's answer to a password comes first.
const PATIENT: Duration = Duration::from_secs(18);

pub(super) struct Login {
    client: Client,
    base: String,
    token: String,
}

impl Login {
    pub(super) fn new(client: Client, origin: &str, token: String) -> Self {
        let base = format!("{}/v1/host", origin.trim_end_matches('/'));
        Self {
            client,
            base,
            token,
        }
    }

    fn call(&self, request: RequestBuilder, time: Duration) -> Result<V> {
        let answer = request.bearer_auth(&self.token).timeout(time).send()?;
        ensure!(answer.status().is_success(), "login {}", answer.status());
        Ok(answer.json()?)
    }

    fn post(&self, path: &str, body: V, time: Duration) -> Result<V> {
        self.call(
            self.client.post(format!("{}{path}", self.base)).json(&body),
            time,
        )
    }

    /// The login of this link in its present state, started by the first call.
    pub(super) fn of(&self, link: &str) -> Result<V> {
        self.post("/logins", json!({"request_key":link}), QUICK)
    }

    pub(super) fn password(&self, login: &V, password: &str) -> Result<V> {
        let path = format!("/logins/{}/password", name(&login["login_id"])?);
        self.post(&path, json!({"password":password}), PATIENT)
    }

    pub(super) fn cancel(&self, login: &V) -> Result<V> {
        let path = format!("/logins/{}/cancel", name(&login["login_id"])?);
        self.post(&path, json!({}), QUICK)
    }

    /// `true` only when Telegram has forgotten the authorization.
    pub(super) fn logout(&self, account: &V) -> Result<bool> {
        let path = format!("/accounts/{}/logout", name(account)?);
        Ok(self.post(&path, json!({}), QUICK)?["state"] == "logged_out")
    }

    /// `active`, `ended` or `unknown`; whatever cannot be read is `unknown`.
    pub(super) fn authorization(&self, account: &V) -> &'static str {
        let read = || {
            let url = format!("{}/accounts/{}/authorization", self.base, name(account)?);
            self.call(self.client.get(url), QUICK)
        };
        match read().map(|a| a["state"].as_str().map(str::to_owned)) {
            Ok(Some(state)) if state == "active" => "active",
            Ok(Some(state)) if state == "ended" => "ended",
            _ => "unknown",
        }
    }
}

/// An id of the login service, safe in a path.
fn name(id: &V) -> Result<&str> {
    id.as_str()
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .context("id")
}
