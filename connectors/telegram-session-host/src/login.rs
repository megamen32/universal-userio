//! The login service that signs a person's own account in (`tsh-login`). A login is named by its
//! link, so it can be found again after a restart of this process. Its QR text and the password
//! only pass through memory: nothing here is stored or logged.
use super::{links::Links, *};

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

impl Links {
    /// Tells UserIO how the login ended. `None` while the person is still at it.
    pub(super) fn advance(&self, link: &str, login: &V) -> Result<Option<V>> {
        match login["state"].as_str() {
            Some("connected") => {
                let person = login["telegram_user_id"].as_i64().context("person")?;
                let name = [&login["display_name"], &login["username"]]
                    .into_iter()
                    .filter_map(V::as_str)
                    .find(|name| !name.trim().is_empty());
                let view = self.core(
                    "finish",
                    &json!({"request_id":link,"account_ref":format!("telegram:{person}"),
                        "host_account":login["account_id"],"display_name":name.unwrap_or("Telegram"),
                        "premium":login["premium"]}),
                )?;
                let _ = self.changed.send(());
                Ok(view)
            }
            Some("failed" | "cancelled" | "expired") => self.core(
                "fail",
                &json!({"request_id":link,"reason":login["reason"].as_str().unwrap_or_default()}),
            ),
            _ => Ok(None),
        }
    }

    /// Carries a login on without the page, and leaves nothing behind one that has come to
    /// nothing: a person who signed in too late is logged out again.
    pub(super) fn settle(&self, link: &str, row: &V) -> Result<()> {
        let mut login = self.login.of(link)?;
        if row["state"] == "awaiting_person" {
            return self.advance(link, &login).map(|_| ());
        }
        let ended = |login: &V| {
            let state = login["state"].as_str();
            matches!(
                state,
                Some("connected" | "failed" | "cancelled" | "expired")
            )
        };
        if !ended(&login) {
            login = self.login.cancel(&login)?;
        }
        if ended(&login)
            && (login["state"] != "connected" || self.login.logout(&login["account_id"])?)
        {
            self.core("settled", &json!({"request_id":link}))?;
        }
        Ok(())
    }
}

/// An id of the login service, safe in a path.
fn name(id: &V) -> Result<&str> {
    id.as_str()
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .context("id")
}
