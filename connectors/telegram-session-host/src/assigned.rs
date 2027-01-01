//! Accounts the broker assigned to one consumer (`BROKER_CONSUMER`). One process serves all of
//! them: every few seconds it reads the broker's list, and an account comes and goes without a
//! restart. Each one gets a reader, a store and credentials of its own, so a broken account stops
//! nobody else. UserIO gives an account to the consumer's key alone and names its credentials;
//! nothing here has to survive a restart, the broker names the accounts again.
use super::{
    accounts, claim,
    links::{Place, Running, read},
    settings::BrokerSettings,
    *,
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Instant,
};

const TICK: Duration = Duration::from_secs(5);
/// How long an account that could not start, or that UserIO refused, waits before another try.
const WAIT: Duration = Duration::from_secs(5);
const LONGEST: Duration = Duration::from_secs(60);
/// A claim nobody renews for this long is free for another process.
const LEASE: i64 = 30;
const REQUESTS: usize = 256;
/// One stuck account must not take every request thread.
const REQUESTS_PER_ACCOUNT: usize = 16;

struct Me {
    account_ref: String,
    display_name: String,
}

/// Who the key is, by what Telegram says of it: the name, or the username, or the number.
fn who(me: &V) -> Result<Me> {
    let id = me["id"].as_i64().filter(|n| *n > 0).context("get_me id")?;
    let word = |key: &str| me[key].as_str().unwrap_or_default().trim();
    let account_ref = format!("telegram:{id}");
    let display_name = [
        [word("first_name"), word("last_name")].join(" ").trim().to_owned(),
        word("username").to_owned(),
        account_ref.clone(),
    ]
    .into_iter()
    .find(|name| !name.is_empty())
    .unwrap();
    Ok(Me {
        account_ref,
        display_name,
    })
}

/// Asks the host who the account is, with a grant that goes back at once: an account nobody can
/// use is never offered, and the grant of the account that follows belongs to its own reader.
fn probe(client: &Client, host: &str, token: &str, account: &str) -> Result<Me> {
    let (claims, notices) = database(Path::new(":memory:"))?;
    let app = AccountApp {
        client: client.clone(),
        host: host.to_owned(),
        host_token: token.to_owned(),
        host_account: account.to_owned(),
        account: String::new(),
        sink: String::new(),
        inbound: String::new(),
        auth: String::new(),
        grant: Mutex::new(V::Null),
        claims: Mutex::new(claims),
        notices: Mutex::new(notices),
        linked: true,
        stopped: AtomicBool::new(false),
    };
    let found = app.submit("get_me", json!({}), None).and_then(|me| who(&me));
    app.stop();
    found
}

struct Assigned {
    client: Client,
    broker: BrokerSettings,
    core: String,
    sink: String,
    host: String,
    host_token: String,
    secret: String,
    holder: String,
    claims: Mutex<Connection>,
    dir: PathBuf,
    running: Mutex<HashMap<String, Running>>,
    /// What UserIO calls each running account; it is told so on every tick.
    names: Mutex<HashMap<String, String>>,
    /// Accounts UserIO still knows under this consumer that the broker lists no more.
    gone: Mutex<HashSet<String>>,
    /// An account that could not start yet, and when to try it again.
    waiting: Mutex<HashMap<String, (Instant, Duration)>>,
}

impl Assigned {
    /// `None` when UserIO refuses; an error when it does not answer.
    fn core(&self, body: &V) -> Result<Option<V>> {
        let answer = self
            .client
            .post(format!("{}/serve", self.core))
            .bearer_auth(&self.secret)
            .json(body)
            .timeout(Duration::from_secs(15))
            .send()?;
        if answer.status().is_client_error() {
            return Ok(None);
        }
        Ok(Some(answer.error_for_status()?.json()?))
    }

    fn file(&self, account: &str) -> PathBuf {
        self.dir.join(format!("{account}.sqlite"))
    }

    /// Stops the account: the grant goes back, and the claim is free for another process.
    fn stop(&self, running: &mut HashMap<String, Running>, account: &str) {
        self.names.lock().unwrap().remove(account);
        if let Some(gone) = running.remove(account) {
            gone.app.stopped.store(true, SeqCst);
            let _ = claim::release(&self.claims.lock().unwrap(), account, &self.holder);
            // A request of this account may hold the grant for a while; nobody waits for it.
            thread::spawn(move || gone.app.stop());
        }
    }

    /// Next try in twice the time, at most a minute.
    fn wait(&self, account: &str) {
        let mut waiting = self.waiting.lock().unwrap();
        let pause = waiting
            .get(account)
            .map_or(WAIT, |(_, pause)| (*pause * 2).min(LONGEST));
        waiting.insert(account.to_owned(), (Instant::now() + pause, pause));
    }

    fn waiting_for(&self, account: &str) -> bool {
        self.waiting
            .lock()
            .unwrap()
            .get(account)
            .is_some_and(|(at, _)| *at > Instant::now())
    }

    fn start(&self, account: &str, me: &Me, row: &V) -> Result<Running> {
        let text = |key: &str| Ok::<_, anyhow::Error>(row[key].as_str().context("served")?.into());
        let (claims, notices) = database(&self.file(account))?;
        let app = Arc::new(AccountApp {
            client: self.client.clone(),
            host: self.host.clone(),
            host_token: self.host_token.clone(),
            host_account: account.to_owned(),
            account: me.account_ref.clone(),
            sink: self.sink.clone(),
            inbound: text("inbound_token")?,
            auth: format!("Bearer {}", text("connector_token")?),
            grant: Mutex::new(V::Null),
            claims: Mutex::new(claims),
            notices: Mutex::new(notices),
            linked: true,
            stopped: AtomicBool::new(false),
        });
        let failing = Arc::new(AtomicBool::new(false));
        let (reads, flag, name) = (app.clone(), failing.clone(), format!("assigned {account}"));
        let reader = thread::Builder::new().spawn(move || read(&reads, &name, &flag))?;
        Ok(Running {
            app,
            reader,
            failing,
            calls: Arc::default(),
        })
    }

    /// Makes the running accounts equal to the broker's list and to what UserIO accepts.
    fn sync(&self) -> Result<()> {
        let listed: HashSet<String> = accounts::read(&self.client, &self.broker)?.into_iter().collect();
        let now = Utc::now().timestamp();
        let (mut serving, fresh) = {
            let mut running = self.running.lock().unwrap();
            let left: Vec<String> = running
                .keys()
                .filter(|account| !listed.contains(*account))
                .cloned()
                .collect();
            for account in left {
                self.gone.lock().unwrap().insert(account.clone());
                self.waiting.lock().unwrap().remove(&account);
                self.stop(&mut running, &account);
            }
            let kept: Vec<String> = running.keys().cloned().collect();
            for account in kept {
                // A claim that ran out while nobody asked is taken again, unless another process has it.
                let renewed = claim::renew(&self.claims.lock().unwrap(), &account, &self.holder, now, LEASE)
                    .unwrap_or(false);
                let held = renewed
                    || claim::take(&self.claims.lock().unwrap(), &account, &self.holder, now, LEASE)
                        .unwrap_or(false);
                if !held {
                    self.stop(&mut running, &account);
                }
            }
            let names = self.names.lock().unwrap();
            let serving: Vec<V> = running
                .iter()
                .map(|(account, r)| {
                    // A name never heard of falls back to the reference, never to nothing.
                    let name = names.get(account).unwrap_or(&r.app.account);
                    json!({"host_account":account,"account_ref":r.app.account,"display_name":name})
                })
                .collect();
            let fresh: Vec<String> = listed
                .iter()
                .filter(|account| !running.contains_key(*account) && !self.waiting_for(account))
                .cloned()
                .collect();
            (serving, fresh)
        };
        // A new account is asked who it is before UserIO hears of it.
        let mut probed = HashMap::new();
        for account in fresh {
            if !claim::take(&self.claims.lock().unwrap(), &account, &self.holder, now, LEASE)? {
                continue; // Another process serves it.
            }
            match probe(&self.client, &self.host, &self.host_token, &account) {
                Ok(me) => {
                    serving.push(json!({"host_account":account,"account_ref":me.account_ref,"display_name":me.display_name}));
                    probed.insert(account, me);
                }
                Err(_) => {
                    eprintln!("assigned {account}: cannot start");
                    let _ = claim::release(&self.claims.lock().unwrap(), &account, &self.holder);
                    self.wait(&account);
                }
            }
        }
        let gone: Vec<String> = self.gone.lock().unwrap().iter().cloned().collect();
        let Some(answer) = self.core(&json!({"consumer":self.broker.consumer,"serving":serving,"gone":gone}))? else {
            eprintln!("assigned accounts refused by UserIO; the running accounts stay");
            return Ok(());
        };
        let named = |key: &'static str| -> Result<HashSet<String>> {
            answer[key]
                .as_array()
                .context(key)?
                .iter()
                .map(|row| row["host_account"].as_str().context("host").map(str::to_owned))
                .collect()
        };
        let (served, known) = (named("served")?, named("known")?);
        let mut running = self.running.lock().unwrap();
        for row in answer["served"].as_array().context("served")? {
            let account = row["host_account"].as_str().context("host")?;
            let Some(me) = probed.remove(account) else {
                continue;
            };
            match self.start(account, &me, row) {
                Ok(started) => {
                    self.names.lock().unwrap().insert(account.to_owned(), me.display_name);
                    running.insert(account.to_owned(), started);
                    self.waiting.lock().unwrap().remove(account);
                }
                Err(_) => {
                    eprintln!("assigned {account}: cannot start");
                    let _ = claim::release(&self.claims.lock().unwrap(), account, &self.holder);
                    self.wait(account);
                }
            }
        }
        // Asked for but not served: the account is somebody's at UserIO. Its claim goes back.
        for account in probed.keys() {
            let _ = claim::release(&self.claims.lock().unwrap(), account, &self.holder);
            self.wait(account);
        }
        // What UserIO would not serve is let go here too, and asked again later.
        let refused: Vec<String> = running
            .keys()
            .filter(|account| !served.contains(*account))
            .cloned()
            .collect();
        for account in refused {
            self.stop(&mut running, &account);
            self.wait(&account);
        }
        let mut gone = self.gone.lock().unwrap();
        gone.clear();
        gone.extend(known.into_iter().filter(|account| !listed.contains(account)));
        Ok(())
    }

    fn route(&self, req: &mut Request, path: &str) -> (u16, V) {
        let refused = (404, V::Null);
        let Some((account, rest)) = path
            .strip_prefix("/assigned/")
            .and_then(|p| p.split_at_checked(36))
        else {
            return refused;
        };
        let running = self.running.lock().unwrap();
        let Some((app, calls)) = running
            .get(account)
            .map(|r| (r.app.clone(), r.calls.clone()))
        else {
            return refused;
        };
        drop(running);
        match Place::take(&calls, REQUESTS_PER_ACCOUNT) {
            Some(_place) => app.answer(req, rest),
            None => (503, V::Null),
        }
    }
}

pub(super) fn run(server: Server, broker: BrokerSettings) -> Result<()> {
    ensure!(
        var("ACCOUNT_REF").is_err() && var("HOST_ACCOUNT").is_err(),
        "one mode at a time"
    );
    let userio = var("USERIO_URL")?.trim_end_matches('/').to_owned();
    let dir = PathBuf::from(var("CLAIMS")?);
    fs::create_dir_all(&dir)?;
    let (claims, _) = database(&dir.join("index.sqlite"))?;
    let assigned = Arc::new(Assigned {
        client: http_client()?,
        broker,
        core: format!("{userio}/v1/assigned-accounts/internal"),
        sink: format!("{userio}/v1/messages"),
        host: format!("{}/v1/cloud", var("HOST_URL")?.trim_end_matches('/')),
        host_token: secret("HOST_TOKEN_FILE")?,
        secret: secret("ASSIGNED_SECRET_FILE")?,
        holder: format!("{}-{}", std::process::id(), Utc::now().timestamp_micros()),
        claims: Mutex::new(claims),
        dir,
        running: Mutex::default(),
        names: Mutex::default(),
        gone: Mutex::default(),
        waiting: Mutex::default(),
    });
    let keeper = assigned.clone();
    let keeping = thread::spawn(move || loop {
        // Without an answer the accounts go on as they are.
        if keeper.sync().is_err() {
            eprintln!("broker or UserIO unavailable; the running accounts stay");
        }
        thread::sleep(TICK);
    });
    thread::spawn(move || {
        // It never returns: without it no account would come or go, so the supervisor starts anew.
        let _ = keeping.join();
        std::process::exit(1);
    });
    let requests = Arc::default();
    for mut req in server.incoming_requests() {
        let Some(place) = Place::take(&requests, REQUESTS) else {
            reply(req, 503, V::Null);
            continue;
        };
        let assigned = assigned.clone();
        thread::spawn(move || {
            let _place = place;
            let path = req.url().split('?').next().unwrap_or_default().to_owned();
            let (status, body) = assigned.route(&mut req, &path);
            reply(req, status, body);
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
    };

    /// A session host answering the grant and operation contract until the test is over.
    fn host(alive: bool) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let lines = seen.clone();
        thread::spawn(move || {
            let until = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < until {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                let mut text = String::new();
                let mut buffer = [0; 4096];
                let head = loop {
                    let size = stream.read(&mut buffer).unwrap();
                    text.push_str(&String::from_utf8_lossy(&buffer[..size]));
                    if let Some(at) = text.find("\r\n\r\n") {
                        break text[..at].to_owned();
                    }
                };
                let length = |text: &str| {
                    text.lines()
                        .find_map(|line| {
                            let line = line.to_ascii_lowercase();
                            line.strip_prefix("content-length: ")
                                .map(|n| n.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0)
                };
                let mut body = text.split_once("\r\n\r\n").unwrap().1.to_owned();
                while body.len() < length(&head) {
                    let size = stream.read(&mut buffer).unwrap();
                    body.push_str(&String::from_utf8_lossy(&buffer[..size]));
                }
                let line = head.lines().next().unwrap().to_owned();
                lines.lock().unwrap().push(format!("{line} {body}"));
                let path = line.split_whitespace().nth(1).unwrap();
                let (status, reason, reply) = if path == "/v1/cloud/grants" {
                    if alive {
                        (200, "OK", r#"{"account_handle":"a.0","grant_epoch":1,"expires_at":"2099-01-01T00:00:00Z","methods":["get_me"],"capabilities":["rpc"]}"#)
                    } else {
                        (503, "Unavailable", r#"{"code":"cloud_runtime_unavailable"}"#)
                    }
                } else if path == "/v1/cloud/operations" {
                    (200, "OK", r#"{"operation_id":"op","state":"succeeded","result":{"id":42,"first_name":"Ann","last_name":" Lee ","username":"ann"}}"#)
                } else {
                    (200, "OK", r#"{"revoked":true}"#)
                };
                write!(stream, "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{reply}", reply.len()).unwrap();
            }
        });
        (format!("http://{address}"), seen)
    }

    #[test]
    fn a_live_key_tells_who_it_is_and_gives_its_grant_back() {
        let (host, seen) = host(true);
        let me = probe(&Client::new(), &format!("{host}/v1/cloud"), "token", "account").unwrap();
        assert_eq!((me.account_ref.as_str(), me.display_name.as_str()), ("telegram:42", "Ann Lee"));
        let seen = seen.lock().unwrap();
        let posts = |path: &str| seen.iter().filter(|line| line.starts_with(&format!("POST {path}"))).count();
        assert_eq!(posts("/v1/cloud/grants"), 1);
        assert!(seen.iter().any(|line| line.starts_with("POST /v1/cloud/operations") && line.contains(r#""method":"get_me""#)));
        assert_eq!(seen.iter().filter(|line| line.starts_with("DELETE /v1/cloud/grants/")).count(), 1);
    }

    #[test]
    fn a_dead_key_is_nobody_and_nothing_more_is_asked_of_the_host() {
        let (host, seen) = host(false);
        assert!(probe(&Client::new(), &format!("{host}/v1/cloud"), "token", "dead").is_err());
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_name_without_words_falls_back_to_the_username_then_the_ref() {
        let named = |first: V, last: V, user: V| {
            who(&json!({"id": 7, "first_name": first, "last_name": last, "username": user})).unwrap()
        };
        assert_eq!(named(json!(""), json!(""), json!("ann")).display_name, "ann");
        assert_eq!(named(V::Null, V::Null, V::Null).display_name, "telegram:7");
        assert!(who(&json!({"id": 0})).is_err());
    }
}
