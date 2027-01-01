//! Per-account worker with independent startup, event delivery and backoff.
use super::*;
use std::path::PathBuf;

pub(super) struct Runtime {
    pub broker: settings::BrokerSettings,
    pub host: String,
    pub host_token: String,
    pub userio: String,
    pub registration_token: String,
    pub claims: PathBuf,
    pub client: Client,
}

struct Registration {
    id: String,
    inbound: String,
    auth: String,
}

impl Runtime {
    fn register(&self, app: &AccountApp, active: bool) -> Result<Option<Registration>> {
        let row: V = self
            .client
            .post(format!("{}/v1/broker-accounts", self.userio))
            .bearer_auth(&self.registration_token)
            .json(
                &json!({"consumer":self.broker.consumer,"host_account":app.host_account,
                         "account_ref":app.account,"active":active}),
            )
            .send()?
            .error_for_status()?
            .json()?;
        ensure!(row["account_ref"] == app.account && row["active"] == active);
        if !active {
            return Ok(None);
        }
        let text = |field: &str| {
            row[field]
                .as_str()
                .filter(|s: &&str| !s.is_empty())
                .context("registration")
        };
        let id = text("id")?;
        ensure!(id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()));
        Ok(Some(Registration {
            id: id.into(),
            inbound: text("inbound_token")?.into(),
            auth: format!("Bearer {}", text("connector_token")?),
        }))
    }

    fn start(
        &self,
        host_account: &str,
        wanted: &AtomicBool,
    ) -> Result<(Registration, Arc<AccountApp>)> {
        let broker_claim = claim::take(&self.claims, "host", host_account)?;
        let (db, notices) = database(&self.claims)?;
        let mut app = AccountApp {
            client: self.client.clone(),
            host: self.host.clone(),
            host_token: self.host_token.clone(),
            host_account: host_account.into(),
            account: String::new(),
            sink: format!("{}/v1/messages", self.userio),
            inbound: String::new(),
            auth: String::new(),
            grant: Mutex::new(V::Null),
            claims: Mutex::new(db),
            notices: Mutex::new(notices),
            linked: true,
            stopped: AtomicBool::new(false),
            reader_fences: vec![broker_claim],
            requests: Arc::default(),
        };
        // A failed startup has no reader. The host expires unused grants;
        // do not revoke a handle another process may already be using.
        let me = app.submit("get_me", json!({}), None)?;
        let id = me["id"]
            .as_i64()
            .filter(|n| *n > 0)
            .context("account identity")?;
        app.account = format!("telegram:{id}");
        app.reader_fences
            .push(claim::take(&self.claims, "identity", &app.account)?);
        ensure!(wanted.load(SeqCst));
        let reg = self.register(&app, true)?.context("registration")?;
        app.inbound.clone_from(&reg.inbound);
        app.auth.clone_from(&reg.auth);
        Ok((reg, Arc::new(app)))
    }

    pub fn run(&self, host_account: &str, wanted: &AtomicBool, router: &discovery::Routes) {
        while wanted.load(SeqCst) {
            match self.start(host_account, wanted) {
                Ok((reg, app)) => {
                    router.lock().unwrap().insert(reg.id.clone(), app.clone());
                    let mut heartbeat = std::time::Instant::now();
                    while wanted.load(SeqCst) {
                        if heartbeat.elapsed() >= Duration::from_secs(30) {
                            match self.register(&app, true) {
                                Ok(Some(current))
                                    if current.id == reg.id
                                        && current.auth == reg.auth
                                        && current.inbound == reg.inbound =>
                                {
                                    heartbeat = std::time::Instant::now()
                                }
                                _ => {
                                    // Do not continue reading for a key UserIO no longer accepts.
                                    break;
                                }
                            }
                        }
                        if app.poll().is_err() {
                            thread::sleep(Duration::from_secs(1));
                        }
                    }
                    app.stopped.store(true, SeqCst);
                    router.lock().unwrap().remove(&reg.id);
                    // This writes the same desired state on every attempt.
                    if !wanted.load(SeqCst) && (0..3).all(|_| self.register(&app, false).is_err()) {
                        eprintln!("account removal not confirmed; registration will expire");
                    }
                    // Dropping the application releases the fences after any in-flight call.
                }
                Err(_) => eprintln!("broker account startup deferred"),
            }
            if wanted.load(SeqCst) {
                thread::sleep(Duration::from_secs(1));
            }
        }
    }
}
