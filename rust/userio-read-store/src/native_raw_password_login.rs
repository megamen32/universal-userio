//! Actual local raw JSON password login on the activated retained writer.
//! The existing password verifier and stored bearer matcher remain the
//! only credential checks. No external/login-code/provider grant or route.
use super::{raw_http_head::PendingPrimaryMcp, NativeReadReply, NativeWebSessionReply};
use crate::{
    password_verification::{verify_password, PasswordRecord},
    private_stored_token::{match_stored_bearer, Scope},
    private_token_digest::credential_digest,
    ReadStore,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{params, Connection, TransactionBehavior};
use serde::Deserialize;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Deserialize)]
struct Login {
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
}

#[derive(PartialEq, Eq)]
struct PasswordRow {
    id: String,
    username: String,
    role: String,
    salt: Vec<u8>,
    expected: Vec<u8>,
    iterations: i64,
    auth_kind: Option<String>,
}
impl PasswordRow {
    fn record(&self) -> PasswordRecord<'_> {
        PasswordRecord {
            salt: &self.salt,
            expected: &self.expected,
            iterations: self.iterations,
            auth_kind: self.auth_kind.as_deref(),
        }
    }
}
fn selected_password_row(db: &Connection, name: &str) -> Result<Option<PasswordRow>, ()> {
    let mut statement = db
        .prepare(
            "SELECT id,username,role,password_salt,password_hash,password_iterations,auth_kind
        FROM main.users WHERE username=?1 COLLATE NOCASE LIMIT 2",
        )
        .map_err(|_| ())?;
    let mut rows = statement.query([name.trim()]).map_err(|_| ())?;
    let first = rows
        .next()
        .map_err(|_| ())?
        .map(|row| {
            Ok::<_, rusqlite::Error>(PasswordRow {
                id: row.get(0)?,
                username: row.get(1)?,
                role: row.get(2)?,
                salt: row.get(3)?,
                expected: row.get(4)?,
                iterations: row.get(5)?,
                auth_kind: row.get(6)?,
            })
        })
        .transpose()
        .map_err(|_| ())?;
    if rows.next().map_err(|_| ())?.is_some() {
        return Err(());
    }
    Ok(first)
}

fn now() -> Result<f64, ()> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .map_err(|_| ())
}
fn fresh_token() -> Result<(String, String), ()> {
    let rng = SystemRandom::new();
    let mut bytes = [0u8; 32];
    let mut id = [0u8; 16];
    rng.fill(&mut bytes).map_err(|_| ())?;
    rng.fill(&mut id).map_err(|_| ())?;
    id[6] = (id[6] & 0x0f) | 0x40;
    id[8] = (id[8] & 0x3f) | 0x80;
    let token = format!("uio_{}", URL_SAFE_NO_PAD.encode(bytes));
    let identity = format!(
        "token_{}",
        id.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    Ok((identity, token))
}
fn verify_issued(
    db: &Connection,
    token: &str,
    id: &str,
    owner: &PasswordRow,
    stamp: f64,
) -> Result<(), ()> {
    let receipt = match_stored_bearer(db, token, stamp)
        .map_err(|_| ())?
        .ok_or(())?;
    let m = receipt.metadata();
    if m.owner_id() != owner.id
        || m.username() != owner.username
        || m.role() != owner.role
        || m.token_id() != id
        || !matches!(m.scope(), Scope::PersonalFull)
    {
        return Err(());
    }
    let digest = credential_digest(token);
    let exact:bool=db.query_row("SELECT count(*)=1 FROM main.api_tokens
        WHERE id=?1 COLLATE BINARY AND user_id=?2 COLLATE BINARY AND token_hash=?3 AND created_at=?4
        AND revoked_at IS NULL AND kind='personal' AND token_type='access'
        AND expires_at IS NULL AND oauth_client_id IS NULL AND scope IS NULL AND account_refs IS NULL",
        params![id,owner.id,digest.as_slice(),stamp],|r|r.get(0)).map_err(|_|())?;
    if !exact {
        return Err(());
    }
    Ok(())
}
fn authenticated_password(db: &Connection, login: &Login) -> Result<Option<PasswordRow>, ()> {
    let row = selected_password_row(db, &login.username)?;
    let comparison =
        verify_password(&login.password, row.as_ref().map(PasswordRow::record)).map_err(|_| ())?;
    let Some(owner) = row.filter(|_| comparison.is_some()) else {
        return Ok(None);
    };
    if owner.id.trim().is_empty()
        || owner.username.trim().is_empty()
        || owner.id.chars().any(char::is_control)
        || owner.username.chars().any(char::is_control)
        || !matches!(owner.role.as_str(), "user" | "owner")
    {
        return Err(());
    }
    Ok(Some(owner))
}
fn issue(
    store: &ReadStore,
    writer: &mut Connection,
    login: Login,
) -> Result<Option<NativeReadReply>, ()> {
    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| ())?;
    let Some(owner) = authenticated_password(&tx, &login)? else {
        tx.rollback().map_err(|_| ())?;
        return Ok(None);
    };
    let stamp = now()?;
    let (id, token) = fresh_token()?;
    let digest = credential_digest(&token);
    let inserted = tx
        .execute(
            "INSERT INTO main.api_tokens
        (id,user_id,token_hash,created_at,revoked_at,kind,token_type)
        VALUES(?1,?2,?3,?4,NULL,'personal','access')",
            params![id, owner.id, digest.as_slice(), stamp],
        )
        .map_err(|_| ())?;
    if inserted != 1 || selected_password_row(&tx, &login.username)?.as_ref() != Some(&owner) {
        return Err(());
    }
    verify_issued(&tx, &token, &id, &owner, stamp)?;
    tx.commit().map_err(|_| ())?;
    // The raw token never leaves custody unless the actual writer commit
    // and both retained connections observe the exact stored token and user.
    verify_issued(writer, &token, &id, &owner, stamp)?;
    verify_issued(&store.connection, &token, &id, &owner, stamp)?;
    Ok(Some(NativeReadReply {
        status: 200,
        body: json!({"token":token,"token_type":"Bearer",
        "user":{"id":owner.id,"username":owner.username,"role":owner.role}}),
    }))
}

pub(super) fn serve_password_login(
    pending: PendingPrimaryMcp<'_>,
    store: &ReadStore,
    writer: &mut Connection,
) -> NativeReadReply {
    let head = pending.head();
    let value = |name: &str| {
        head.header_pairs()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    };
    if value("Origin").is_some_and(|s| !s.is_empty())
        || value("Authorization").is_some()
        || !matches!(value("Sec-Fetch-Site"), None | Some("same-origin" | "none"))
        || value("Content-Type") != Some("application/json")
    {
        return NativeReadReply {
            status: 403,
            body: json!({"error":"forbidden"}),
        };
    }
    let invalid = || NativeReadReply {
        status: 401,
        body: json!({"error":"invalid credentials"}),
    };
    let message = match pending.read_body() {
        Ok(v) => v,
        Err(error) => return super::receive_refusal(error),
    };
    let login = match serde_json::from_slice::<Login>(message.body()) {
        Ok(v) => v,
        Err(_) => return invalid(),
    };
    match issue(store, writer, login) {
        Ok(Some(reply)) => reply,
        Ok(None) => invalid(),
        // No reflected credential, underlying database exception or retry.
        Err(()) => NativeReadReply {
            status: 503,
            body: json!({"error":"login service unavailable"}),
        },
    }
}

const WEB_LIFETIME: f64 = 43200.;
fn decode_form_field(raw: &str) -> Result<String, ()> {
    let mut result = Vec::with_capacity(raw.len());
    let mut bytes = raw.as_bytes().iter().copied();
    while let Some(value) = bytes.next() {
        match value {
            b'+' => result.push(b' '),
            b'%' => {
                let high = (bytes.next().ok_or(())? as char).to_digit(16).ok_or(())?;
                let low = (bytes.next().ok_or(())? as char).to_digit(16).ok_or(())?;
                result.push((high * 16 + low) as u8);
            }
            _ => result.push(value),
        }
    }
    String::from_utf8(result).map_err(|_| ())
}
fn parse_web_form(body: &[u8]) -> Result<(Login, String), ()> {
    let body = std::str::from_utf8(body).map_err(|_| ())?;
    let mut login = Login {
        username: String::new(),
        password: String::new(),
    };
    let mut next = String::new();
    for pair in body.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match decode_form_field(key)?.as_str() {
            "username" => login.username = decode_form_field(value)?,
            "password" => login.password = decode_form_field(value)?,
            "next" => next = decode_form_field(value)?,
            _ => {}
        }
    }
    Ok((login, safe_next(&next)))
}
fn safe_next(raw: &str) -> String {
    let path = raw.trim();
    if path.starts_with('/')
        && !path.starts_with("//")
        && path.is_ascii()
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
    {
        path.to_owned()
    } else {
        "/".to_owned()
    }
}
fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}
fn encode_next(value: &str) -> String {
    let mut result = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            result.push(b as char);
        } else if b == b' ' {
            result.push('+');
        } else {
            result.push_str(&format!("%{b:02X}"));
        }
    }
    result
}
fn invalid_web_page(next: &str) -> Vec<u8> {
    let query = encode_next(next);
    let next = escape_html(next);
    // Exact legacy password-only invalid entry page. Passwordless/Telegram
    // options are never advertised by this selected password-only path.
    format!(r#"<!doctype html>
<html lang="ru">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Вход — Universal UserIO</title>
  <link rel="stylesheet" href="/assets/userio-onboarding.css">
  <script src="/assets/userio-onboarding-theme.js"></script>
</head>
<body class="userio-setup-page">
  <main class="userio-setup-shell">
    <header class="userio-setup-header">
      <a class="userio-brand" href="/"><span class="userio-brand-mark" aria-hidden="true">U</span>UserIO</a>
      <nav class="userio-setup-nav"><a href="/signup?next={query}">Регистрация</a></nav>
    </header>
    <div class="userio-setup-main">
      <section class="userio-setup-panel">
        <h1 class="userio-setup-title">Universal UserIO</h1>
        <p class="userio-setup-lead">Войдите, чтобы открыть свои каналы и аккаунты.</p>
        <p class="userio-error" role="alert">Неверный логин или пароль.</p>

        <form method="post" action="/auth/session"><input type="hidden" name="next" value="{next}">
          <label>Логин<input name="username" autocomplete="username" required autofocus></label>
          <label>Пароль<input name="password" type="password" autocomplete="current-password" required></label>
          <button type="submit">Войти</button>
        </form>

        <p>Нет аккаунта? <a href="/signup?next={query}">Зарегистрироваться</a></p>
      </section>
    </div>
  </main>
</body>
</html>"#).into_bytes()
}
fn verify_web_session_row(
    db: &Connection,
    owner: &PasswordRow,
    digest: &[u8; 32],
    expiry: f64,
) -> Result<(), ()> {
    let count:i64=db.query_row("SELECT count(*) FROM main.oauth_sessions s
      JOIN main.users u ON u.id=s.user_id COLLATE BINARY WHERE s.session_hash=?1
      AND s.expires_at=?2 AND u.id=?3 COLLATE BINARY AND u.username=?4 COLLATE BINARY AND u.role=?5 COLLATE BINARY",
      params![digest.as_slice(),expiry,owner.id,owner.username,owner.role],|r|r.get(0)).map_err(|_|())?;
    if count != 1 {
        return Err(());
    }
    Ok(())
}
fn issue_web_session(
    store: &ReadStore,
    writer: &mut Connection,
    login: Login,
    next: String,
) -> Result<NativeWebSessionReply, ()> {
    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| ())?;
    let Some(owner) = authenticated_password(&tx, &login)? else {
        tx.rollback().map_err(|_| ())?;
        return Ok(NativeWebSessionReply::InvalidHtml(invalid_web_page(&next)));
    };
    let mut bytes = [0u8; 32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| ())?;
    let session = URL_SAFE_NO_PAD.encode(bytes);
    let digest = credential_digest(&session);
    let stamp = now()?;
    let expiry = stamp + WEB_LIFETIME;
    if tx
        .execute(
            "INSERT INTO main.oauth_sessions(session_hash,user_id,expires_at) VALUES(?1,?2,?3)",
            params![digest.as_slice(), owner.id, expiry],
        )
        .map_err(|_| ())?
        != 1
        || selected_password_row(&tx, &login.username)?.as_ref() != Some(&owner)
    {
        return Err(());
    }
    verify_web_session_row(&tx, &owner, &digest, expiry)?;
    tx.commit().map_err(|_| ())?;
    verify_web_session_row(writer, &owner, &digest, expiry)?;
    verify_web_session_row(&store.connection, &owner, &digest, expiry)?;
    let cookie_pair = format!("userio_web_session={session}");
    let observed = store
        .resolve_web_session_stage(&[&cookie_pair], stamp)
        .map_err(|_| ())?
        .ok_or(())?;
    let crate::web_session_projection::ObservedWebSession::Projected {
        user_id,
        username,
        role,
        service_account: false,
        read_only: false,
    } = observed
    else {
        return Err(());
    };
    if user_id != owner.id || username != owner.username || role != owner.role {
        return Err(());
    }
    Ok(NativeWebSessionReply::Redirect {
        location: next,
        cookie: format!("{cookie_pair}; Max-Age=43200; Path=/; HttpOnly; SameSite=Lax"),
    })
}
pub(super) fn serve_web_session(
    pending: PendingPrimaryMcp<'_>,
    store: &ReadStore,
    writer: &mut Connection,
) -> NativeWebSessionReply {
    let head = pending.head();
    let value = |name: &str| {
        head.header_pairs()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    };
    let host = value("Host").unwrap_or("");
    let local_origin = format!("http://{host}");
    // Exact direct loopback HTTP. No trust in arbitrary forwarded TLS headers.
    if value("Origin").is_some_and(|origin| !origin.is_empty() && origin != local_origin)
        || value("Authorization").is_some()
        || value("Forwarded").is_some()
        || value("X-Forwarded-Proto").is_some()
        || !matches!(value("Sec-Fetch-Site"), None | Some("same-origin" | "none"))
        || value("Content-Type") != Some("application/x-www-form-urlencoded")
    {
        return NativeWebSessionReply::Json(NativeReadReply {
            status: 403,
            body: json!({"error":"forbidden"}),
        });
    }
    let message = match pending.read_body() {
        Ok(v) => v,
        Err(error) => return NativeWebSessionReply::Json(super::receive_refusal(error)),
    };
    let (login, next) = match parse_web_form(message.body()) {
        Ok(v) => v,
        Err(_) => return NativeWebSessionReply::InvalidHtml(invalid_web_page("/")),
    };
    issue_web_session(store, writer, login, next).unwrap_or_else(|_| {
        NativeWebSessionReply::Json(NativeReadReply {
            status: 503,
            body: json!({"error":"login service unavailable"}),
        })
    })
}
