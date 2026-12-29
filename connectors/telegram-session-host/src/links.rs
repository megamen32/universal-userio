//! Accounts that people connected themselves. One process serves all of them: UserIO says which
//! links are connected, and each one gets a reader, a store and credentials of its own, so a
//! broken account stops nobody else. Nothing about a link has to survive here: after a restart
//! UserIO names the links again and the login service knows its logins by them.
use super::{login::Login, *};
use std::{
    collections::{HashMap, HashSet},
    panic::{catch_unwind, AssertUnwindSafe},
    path::PathBuf,
    sync::atomic::AtomicUsize,
    thread::JoinHandle,
};

const TICK: Duration = Duration::from_secs(2);
/// How often the login service is asked about an account the host does not serve.
const DOUBT: Duration = Duration::from_secs(30);
const REQUESTS: usize = 256;
/// One stuck account must not take every request thread.
const REQUESTS_PER_LINK: usize = 16;

struct Running {
    app: Arc<App>,
    reader: JoinHandle<()>,
    failing: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
}

pub(super) struct Links {
    client: Client,
    core: String,
    sink: String,
    host: String,
    host_token: String,
    secret: String,
    dir: PathBuf,
    pub(super) origin: String,
    pub(super) login: Login,
    running: Mutex<HashMap<String, Running>>,
    /// Told to log out: an answer of UserIO read before that must not bring them back.
    left: Mutex<HashSet<String>>,
    busy: Mutex<HashSet<String>>,
}

pub(super) fn is_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Takes a place for as long as it lives, if there is one.
struct Place(Arc<AtomicUsize>);

impl Place {
    fn take(count: &Arc<AtomicUsize>, most: usize) -> Option<Self> {
        let place = Self(count.clone());
        (count.fetch_add(1, SeqCst) < most).then_some(place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

impl App {
    /// The grant goes back at once, so that the host can let the account go.
    fn stop(&self) {
        self.stopped.store(true, SeqCst);
        let grant = std::mem::take(&mut *self.grant.lock().unwrap());
        if let Some(handle) = grant["account_handle"].as_str() {
            let url = format!("{}/grants/{handle}", self.host);
            let _ = self.client.delete(url).bearer_auth(&self.host_token).send();
        }
    }
}

fn read(app: &App, link: &str, failing: &AtomicBool) {
    let mut pause = 1;
    while !app.stopped.load(SeqCst) {
        let failed = app.poll().is_err();
        failing.store(failed, SeqCst);
        if !failed {
            pause = 1;
        } else if !app.stopped.load(SeqCst) {
            eprintln!("link {link}: stream paused; cursor retained");
            thread::sleep(Duration::from_secs(pause));
            pause = (pause * 2).min(30);
        }
    }
}

impl Links {
    /// `None` when UserIO refuses; an error when it does not answer.
    pub(super) fn core(&self, op: &str, body: &V) -> Result<Option<V>> {
        let url = format!("{}/{op}", self.core);
        let answer = self
            .client
            .post(url)
            .bearer_auth(&self.secret)
            .json(body)
            .timeout(Duration::from_secs(15))
            .send()?;
        if answer.status().is_client_error() {
            return Ok(None);
        }
        Ok(Some(answer.error_for_status()?.json()?))
    }

    fn file(&self, link: &str) -> PathBuf {
        self.dir.join(format!("{link}.sqlite"))
    }

    fn stored(&self) -> Result<Vec<String>> {
        let names = fs::read_dir(&self.dir)?.filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            name.strip_suffix(".sqlite").map(str::to_owned)
        });
        Ok(names.filter(|name| is_id(name)).collect())
    }

    fn start(&self, link: &str, row: &V) -> Result<Running> {
        let text = |key: &str| Ok::<_, anyhow::Error>(row[key].as_str().context("link")?.into());
        let (claims, notices) = database(&self.file(link))?;
        let app = Arc::new(App {
            client: self.client.clone(),
            host: self.host.clone(),
            host_token: self.host_token.clone(),
            host_account: text("host_account")?,
            account: text("account_ref")?,
            sink: self.sink.clone(),
            inbound: text("inbound_token")?,
            auth: format!("Bearer {}", text("connector_token")? as String),
            grant: Mutex::new(V::Null),
            claims: Mutex::new(claims),
            notices: Mutex::new(notices),
            linked: true,
            stopped: AtomicBool::new(false),
        });
        let failing = Arc::new(AtomicBool::new(false));
        let (reads, flag, name) = (app.clone(), failing.clone(), link.to_owned());
        let reader = thread::Builder::new().spawn(move || read(&reads, &name, &flag))?;
        Ok(Running {
            app,
            reader,
            failing,
            calls: Arc::default(),
        })
    }

    fn drop_link(&self, link: &str) {
        let gone = self.running.lock().unwrap().remove(link);
        if let Some(gone) = gone {
            // A request of this account may hold the grant for a while; nobody waits for it.
            gone.app.stopped.store(true, SeqCst);
            thread::spawn(move || gone.app.stop());
        }
    }

    /// Makes the running accounts equal to the connected links.
    fn sync(self: &Arc<Self>, doubt: bool) -> Result<()> {
        let holding = self.stored()?;
        let view = self.core("links", &json!({"holding":holding}))?;
        let view = view.context("refused")?;
        let rows = |key: &str| {
            let rows = view[key].as_array().cloned().context("links")?;
            let named = |row: V| Some((row["request_id"].as_str()?.to_owned(), row));
            Ok::<Vec<(String, V)>, anyhow::Error>(rows.into_iter().filter_map(named).collect())
        };
        let connected: HashMap<_, _> = rows("connected")?.into_iter().collect();
        let known: Vec<String> = self.running.lock().unwrap().keys().cloned().collect();
        for link in known.iter().filter(|link| !connected.contains_key(*link)) {
            self.drop_link(link);
        }
        for (link, row) in &connected {
            if !is_id(link) || self.left.lock().unwrap().contains(link) {
                continue;
            }
            let mut running = self.running.lock().unwrap();
            if running.get(link).is_some_and(|r| !r.reader.is_finished()) {
                continue;
            }
            match self.start(link, row) {
                Ok(started) => drop(running.insert(link.clone(), started)),
                Err(_) => eprintln!("link {link}: cannot start"),
            }
        }
        for (link, _) in rows("gone")? {
            if holding.contains(&link) {
                let _ = fs::remove_file(self.file(&link));
            }
        }
        for (link, row) in rows("open")? {
            self.apart(link, move |links, link| links.settle(link, &row));
        }
        for (link, row) in rows("leaving")? {
            self.apart(link, move |links, link| {
                links.leave(link, &row["host_account"]).map(|_| ())
            });
        }
        if doubt {
            for (link, row) in connected {
                let running = self.running.lock().unwrap();
                if running.get(&link).is_some_and(|r| r.failing.load(SeqCst)) {
                    drop(running);
                    self.apart(link, move |links, link| {
                        if links.login.authorization(&row["host_account"]) == "ended" {
                            links.core(
                                "session-ended",
                                &json!({"request_id":link,"host_account":row["host_account"]}),
                            )?;
                        }
                        Ok(())
                    });
                }
            }
        }
        Ok(())
    }

    /// One piece of work per link at a time, none of them in the way of the others.
    fn apart(
        self: &Arc<Self>,
        link: String,
        work: impl FnOnce(&Links, &str) -> Result<()> + Send + 'static,
    ) {
        if !is_id(&link) || !self.busy.lock().unwrap().insert(link.clone()) {
            return;
        }
        let links = self.clone();
        thread::spawn(move || {
            // A panic must not leave the link busy for good.
            let done = catch_unwind(AssertUnwindSafe(|| work(&links, &link)));
            if !matches!(done, Ok(Ok(()))) {
                eprintln!("link {link}: waits for the login service or UserIO");
            }
            links.busy.lock().unwrap().remove(&link);
        });
    }

    /// Tells UserIO how the login ended. `None` while the person is still at it.
    pub(super) fn advance(&self, link: &str, login: &V) -> Result<Option<V>> {
        match login["state"].as_str() {
            Some("connected") => {
                let person = login["telegram_user_id"].as_i64().context("person")?;
                let name = [&login["display_name"], &login["username"]]
                    .into_iter()
                    .filter_map(V::as_str)
                    .find(|name| !name.trim().is_empty());
                self.core(
                    "finish",
                    &json!({"request_id":link,"account_ref":format!("telegram:{person}"),
                        "host_account":login["account_id"],"display_name":name.unwrap_or("Telegram"),
                        "premium":login["premium"]}),
                )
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
    fn settle(&self, link: &str, row: &V) -> Result<()> {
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

    /// Stops the account and logs it out; `false` until Telegram has confirmed.
    fn leave(&self, link: &str, account: &V) -> Result<bool> {
        self.left.lock().unwrap().insert(link.to_owned());
        self.drop_link(link);
        let out = self.login.logout(account)?;
        if out {
            self.core("left", &json!({"request_id":link}))?;
        }
        Ok(out)
    }

    fn route(&self, req: &mut Request, path: &str) -> (u16, V) {
        let refused = (404, V::Null);
        let Some((link, rest)) = path
            .strip_prefix("/links/")
            .and_then(|p| p.split_at_checked(32))
        else {
            return refused;
        };
        if matches!(rest, "/probe" | "/logout") {
            let known = format!("Bearer {}", self.secret);
            let mut headers = req.headers().iter();
            if !headers.any(|h| h.field.equiv("Authorization") && h.value.as_str() == known) {
                return (401, V::Null);
            }
            if req.method() != &Method::Post || req.body_length().is_none_or(|n| n > 1024) {
                return refused;
            }
            let body: V = serde_json::from_reader(req.as_reader()).unwrap_or_default();
            let status = if rest == "/probe" {
                self.login.authorization(&body["host_account"])
            } else {
                self.left.lock().unwrap().insert(link.to_owned());
                self.drop_link(link);
                match self.login.logout(&body["host_account"]) {
                    Ok(true) => "revoked",
                    _ => "pending",
                }
            };
            return (200, json!({"status":status}));
        }
        let running = self.running.lock().unwrap();
        let Some((app, calls)) = running.get(link).map(|r| (r.app.clone(), r.calls.clone())) else {
            return refused;
        };
        drop(running);
        match Place::take(&calls, REQUESTS_PER_LINK) {
            Some(_place) => app.answer(req, rest),
            None => (503, V::Null),
        }
    }
}

pub(super) fn run(server: Server) -> Result<()> {
    ensure!(
        var("ACCOUNT_REF").is_err() && var("HOST_ACCOUNT").is_err(),
        "one mode at a time"
    );
    let userio = var("USERIO_URL")?.trim_end_matches('/').to_owned();
    let dir = PathBuf::from(var("CLAIMS")?);
    fs::create_dir_all(&dir)?;
    let client = http_client()?;
    let links = Arc::new(Links {
        core: format!("{userio}/v1/account-links/internal"),
        sink: format!("{userio}/v1/messages"),
        host: format!("{}/v1/cloud", var("HOST_URL")?.trim_end_matches('/')),
        host_token: secret("HOST_TOKEN_FILE")?,
        secret: secret("LINK_SECRET_FILE")?,
        origin: var("LINK_ORIGIN")?.trim_end_matches('/').to_owned(),
        login: Login::new(
            client.clone(),
            &var("LOGIN_URL")?,
            secret("LOGIN_TOKEN_FILE")?,
        ),
        client,
        dir,
        running: Mutex::default(),
        left: Mutex::default(),
        busy: Mutex::default(),
    });
    let keeper = links.clone();
    let keeping = thread::spawn(move || {
        let mut asked = std::time::Instant::now();
        loop {
            let doubt = asked.elapsed() >= DOUBT;
            if doubt {
                asked = std::time::Instant::now();
            }
            // Without an answer the accounts go on as they are.
            if keeper.sync(doubt).is_err() {
                eprintln!("links unavailable; the running accounts stay");
            }
            thread::sleep(TICK);
        }
    });
    thread::spawn(move || {
        // It never returns: without it no link would come or go, so the supervisor starts anew.
        let _ = keeping.join();
        std::process::exit(1);
    });
    let requests = Arc::default();
    for mut req in server.incoming_requests() {
        let Some(place) = Place::take(&requests, REQUESTS) else {
            reply(req, 503, V::Null);
            continue;
        };
        let links = links.clone();
        thread::spawn(move || {
            let _place = place;
            let path = req.url().split('?').next().unwrap_or_default().to_owned();
            if path.starts_with(page::PATH) {
                return links.page(req, &path);
            }
            let (status, body) = links.route(&mut req, &path);
            reply(req, status, body);
        });
    }
    Ok(())
}
