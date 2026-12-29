use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, Utc};
use reqwest::blocking::{Client, RequestBuilder};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value as V};
use sha2::{Digest, Sha256};
use std::{
    env::var,
    fs,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use tiny_http::{Header, Method, Request, Response, Server};

mod account;
mod events;
mod format;
mod links;
mod login;
mod media;
mod notices;
mod page;
mod profile;

struct App {
    client: Client,
    host: String,
    host_token: String,
    host_account: String,
    account: String,
    sink: String,
    inbound: String,
    auth: String,
    grant: Mutex<V>,
    claims: Mutex<Connection>,
    notices: Mutex<Connection>,
    /// A client's own account behind a consent link, not an account of the operator.
    linked: bool,
    /// The link has ended: no grant is taken any more.
    stopped: AtomicBool,
}

fn secret(name: &str) -> Result<String> {
    let value = fs::read_to_string(var(name)?)?.trim().to_owned();
    ensure!(!value.is_empty());
    Ok(value)
}

fn supports(g: &V, capability: &str, method: &str) -> bool {
    [("capabilities", capability), ("methods", method)]
        .iter()
        .all(|&(field, name)| {
            g[field]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item == name))
        })
}

fn id(v: &V) -> Result<i64> {
    v.as_i64()
        .filter(|n| (1..=i32::MAX as i64).contains(n))
        .context("message id")
}

impl App {
    fn refresh(&self, stale: Option<&V>) -> Result<V> {
        let mut g = self.grant.lock().unwrap();
        ensure!(!self.stopped.load(SeqCst), "stopped");
        let expires = |v: &V| -> Result<i64> {
            Ok(
                DateTime::parse_from_rfc3339(v["expires_at"].as_str().context("expires")?)?
                    .timestamp(),
            )
        };
        let now = Utc::now().timestamp();
        if !g.is_null() && stale != Some(&g["account_handle"]) && expires(&g)? > now {
            if expires(&g)? - now > 60 {
                return Ok(g.clone());
            }
            let url = format!(
                "{}/grants/{}/renew",
                self.host,
                g["account_handle"].as_str().unwrap()
            );
            let res = self
                .client
                .post(url)
                .bearer_auth(&self.host_token)
                .json(&json!({"grant_epoch":g["grant_epoch"]}))
                .send()?;
            let ok = res.status().is_success();
            let renewed: V = res.json()?;
            if ok {
                ensure!(expires(&renewed)? > now);
                if renewed["methods"].is_array() {
                    *g = renewed;
                } else {
                    g["expires_at"] = renewed["expires_at"].clone();
                }
                return Ok(g.clone());
            }
            ensure!(renewed["code"] == "stale_grant");
        }
        *g = V::Null;
        let next: V = self
            .client
            .post(format!("{}/grants", self.host))
            .bearer_auth(&self.host_token)
            .json(&json!({"account_id":self.host_account}))
            .send()?
            .error_for_status()?
            .json()?;
        ensure!(
            next["account_handle"].is_string()
                && next["grant_epoch"].is_u64()
                && expires(&next)? > now
        );
        *g = next.clone();
        Ok(next)
    }

    fn cloud(&self, build: impl Fn(&V, &str) -> Result<RequestBuilder>) -> Result<V> {
        let mut g = self.refresh(None)?;
        for _ in 0..2 {
            let handle = g["account_handle"].as_str().context("handle")?;
            let response = build(&g, handle)?.bearer_auth(&self.host_token).send()?;
            let ok = response.status().is_success();
            let body: V = response.json()?;
            if ok {
                return Ok(body);
            }
            if body["code"] == "invalid_arguments" {
                bail!("invalid_arguments");
            }
            ensure!(body["code"] == "stale_grant");
            g = self.refresh(Some(&g["account_handle"]))?;
        }
        bail!("stale grant")
    }

    fn lookup(&self, key: &str) -> Result<V> {
        let raw = self.cloud(|_, handle| {
            Ok(self
                .client
                .get(format!("{}/operations:by-key", self.host))
                .query(&[("account", handle), ("key", key)]))
        })?;
        Ok(raw.get("operation").cloned().unwrap_or(raw))
    }

    /// `writes`: the operation puts a message into a chat.
    fn settle(&self, op: V, writes: bool) -> Result<V> {
        self.settle_within(op, writes, 40)
    }

    /// The same for an operation that takes longer, as an upload does. Ten looks a second.
    fn settle_within(&self, mut op: V, writes: bool, looks: u32) -> Result<V> {
        for _ in 0..looks {
            match op["state"].as_str() {
                Some("succeeded") if !op["result"].is_null() => return Ok(op["result"].take()),
                Some("queued" | "running" | "succeeded") => (),
                _ => {
                    self.notice(&op, writes);
                    bail!("unconfirmed")
                }
            }
            let oid = op["operation_id"].as_str().context("operation")?;
            thread::sleep(Duration::from_millis(100));
            op =
                self.cloud(|_, _| Ok(self.client.get(format!("{}/operations/{oid}", self.host))))?;
        }
        bail!("pending")
    }

    fn submit(&self, method: &str, args: V, key: Option<&str>) -> Result<V> {
        let writes = matches!(method, "send_message" | "send_file" | "forward_messages");
        // The host gives an operation 60 seconds at most; only a file needs them.
        let looks = if method == "send_file" { 650 } else { 40 };
        self.cloud(|g, handle| {
            ensure!(supports(g, "rpc", method));
            let mut body = json!({"account_handle":handle,"grant_epoch":g["grant_epoch"],
                "method":method,"arguments":args});
            if let Some(k) = key {
                body["operation_key"] = json!(k);
            }
            if method == "send_file" {
                body["timeout_seconds"] = json!(60);
            }
            Ok(self
                .client
                .post(format!("{}/operations", self.host))
                .json(&body))
        })
        .and_then(|op| self.settle_within(op, writes, looks))
    }

    fn send(
        &self,
        key: &str,
        peer: &str,
        input: &V,
        with_media: bool,
        uncertain: &mut bool,
    ) -> Result<i64> {
        let db = self.claims.lock().unwrap();
        let digest = Sha256::digest(media::intent(input));
        let binding = params![self.account, key, peer, &digest[..]];
        let existing: Option<Option<i64>> = db
            .query_row(
                "SELECT mid FROM claims WHERE account=? AND draft=? AND peer=? AND intent=?",
                binding,
                |row| row.get(0),
            )
            .optional()?;
        let result = match existing {
            Some(Some(mid)) => return Ok(mid),
            Some(None) => self.settle(self.lookup(key)?, true)?,
            None => {
                *uncertain = false;
                let file = with_media.then(|| media::file(input)).transpose()?;
                let plain = json!({"entity":peer,"message":input["text"],"parse_mode":null});
                let mut args = format::styled(plain, input, &self.refresh(None)?);
                let anchor = &input["reply_to"];
                if !anchor.is_null() {
                    let mid: i32 = anchor["message_ref"].as_str().context("ref")?.parse()?;
                    ensure!(
                        mid > 0
                            && anchor["thread_ref"].is_null()
                            && anchor["expected_text"].is_string()
                    );
                    let rows =
                        self.submit("get_messages", json!({"entity":peer,"ids":[mid]}), None)?;
                    ensure!(rows[0]["id"] == mid && rows[0]["message"] == anchor["expected_text"]);
                    args["reply_to"] = json!(mid);
                }
                let method = if let Some(file) = &file {
                    args = self.with_file(args, file)?;
                    "send_file"
                } else {
                    "send_message"
                };
                db.execute(
                    "INSERT INTO claims(account,draft,peer,intent) VALUES(?,?,?,?)",
                    binding,
                )?;
                *uncertain = true;
                self.submit(method, args, Some(key))
                    .or_else(|_| self.settle(self.lookup(key)?, true))?
            }
        };
        let mid = id(&result["id"])?;
        db.execute(
            "UPDATE claims SET mid=? WHERE account=? AND draft=?",
            params![mid, self.account, key],
        )?;
        Ok(mid)
    }

    fn execute(&self, req: V) -> V {
        let rid = &req["request_id"];
        let input = &req["input"];
        let error = |code: &str| {
            json!({"version":1,"request_id":rid,"ok":false,
            "error":{"code":code,"effect":if code=="unknown" {"unknown"} else {"none"}}})
        };
        let with_media = req["operation"] == "media_send";
        let draft = with_media || req["operation"] == "reply";
        if !draft && req["version"] == 1 && req["account_ref"] == self.account && rid.is_string() {
            let op = req["operation"].as_str().unwrap_or_default();
            return match self.account_op(op, input) {
                Ok(result) => {
                    json!({"version":1,"request_id":rid,"ok":true,"effect":"accepted","result":result})
                }
                Err(_) => error("unknown"),
            };
        }
        if !draft || input["kind"] != "draft" {
            return error("unsupported_operation");
        }
        let Some((key, generation)) = rid.as_str().and_then(|s| s.rsplit_once(':')) else {
            return error("invalid_request");
        };
        let peer = input["peer_ref"].as_str().unwrap_or_default();
        if req["version"] != 1
            || req["account_ref"] != self.account
            || key.is_empty()
            || generation.parse::<u64>().is_err()
            || peer.parse::<i64>().unwrap_or(0) == 0
            || with_media == (input["attachments"] == json!([]))
            || !input["conversation_id"].is_string()
            || !input["text"]
                .as_str()
                .is_some_and(|s| with_media || !s.trim().is_empty())
        {
            return error("invalid_request");
        }
        let mut uncertain = true;
        match self.send(key, peer, input, with_media, &mut uncertain) {
            Ok(mid) => json!({"version":1,"request_id":rid,"ok":true,"effect":"accepted",
                "result":{"status":"sent","peer_ref":peer,"message_ref":mid.to_string()}}),
            Err(_) if uncertain => error("unknown"),
            Err(_) => error("invalid_request"),
        }
    }

    /// The connector contract of this one account; `path` is relative to its base URL.
    fn answer(&self, req: &mut Request, path: &str) -> (u16, V) {
        if !req
            .headers()
            .iter()
            .any(|h| h.field.equiv("Authorization") && h.value.as_str() == self.auth)
        {
            (401, V::Null)
        } else if req.method() == &Method::Get && path == "/v1/capabilities" {
            match self.refresh(None) {
                Ok(g) => (200, json!({"version":1,"capabilities":self.offers(&g)})),
                Err(_) => (503, V::Null),
            }
        } else if req.method() == &Method::Post
            && path == "/v1/execute"
            && req.body_length().is_some_and(|n| n <= media::REQUEST)
        {
            let _turn = (req.body_length() > Some(media::SMALL))
                .then(|| media::TURN.lock().unwrap_or_else(|e| e.into_inner()));
            (
                200,
                self.execute(serde_json::from_reader(req.as_reader()).unwrap_or_default()),
            )
        } else {
            (404, V::Null)
        }
    }
}

fn reply(req: Request, status: u16, body: V) {
    let _ = req.respond(
        Response::from_string(body.to_string())
            .with_status_code(status)
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
    );
}

/// The durable state of accounts, and a second connection for their notices.
fn database(path: &Path) -> Result<(Connection, Connection)> {
    let db = Connection::open(path)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS gap_pages(account TEXT,cursor TEXT,peer TEXT,mid INTEGER,body TEXT,PRIMARY KEY(account,cursor,peer,mid));")?;
    db.execute_batch("PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS claims(account TEXT,draft TEXT,peer TEXT,intent BLOB,mid INTEGER,PRIMARY KEY(account,draft));")?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS feed(seq INTEGER PRIMARY KEY AUTOINCREMENT,account TEXT,key TEXT,body TEXT,UNIQUE(account,key));
        CREATE TABLE IF NOT EXISTS mutations(account TEXT,key TEXT,intent BLOB,PRIMARY KEY(account,key));")?;
    let notices = Connection::open(path)?;
    notices.execute_batch(notices::SCHEMA)?;
    Ok((db, notices))
}

fn http_client() -> Result<Client> {
    Ok(Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(36))
        .build()?)
}

fn main() -> Result<()> {
    let server = Server::http(("127.0.0.1", var("PORT")?.parse::<u16>()?))
        .map_err(|_| anyhow::anyhow!("bind"))?;
    if var("LINK_SECRET_FILE").is_ok() {
        return links::run(server);
    }
    let (db, notices) = database(Path::new(&var("CLAIMS")?))?;
    let app = Arc::new(App {
        client: http_client()?,
        host: format!("{}/v1/cloud", var("HOST_URL")?.trim_end_matches('/')),
        host_token: secret("HOST_TOKEN_FILE")?,
        host_account: var("HOST_ACCOUNT")?,
        account: var("ACCOUNT_REF")?,
        sink: format!("{}/v1/messages", var("USERIO_URL")?.trim_end_matches('/')),
        inbound: secret("INBOUND_TOKEN_FILE")?,
        auth: format!("Bearer {}", secret("CONNECTOR_TOKEN_FILE")?),
        grant: Mutex::new(V::Null),
        claims: Mutex::new(db),
        notices: Mutex::new(notices),
        linked: false,
        stopped: AtomicBool::new(false),
    });
    app.refresh(None)?;
    let renewal = app.clone();
    thread::spawn(move || loop {
        thread::sleep(Duration::from_secs(10));
        if renewal.refresh(None).is_err() {
            eprintln!("grant renewal unavailable");
        }
    });
    let stream = app.clone();
    thread::spawn(move || loop {
        if stream.poll().is_err() {
            eprintln!("stream paused; cursor retained");
            thread::sleep(Duration::from_secs(1));
        }
    });
    for mut req in server.incoming_requests() {
        let path = req.url().to_owned();
        let (status, body) = app.answer(&mut req, &path);
        reply(req, status, body);
    }
    Ok(())
}
