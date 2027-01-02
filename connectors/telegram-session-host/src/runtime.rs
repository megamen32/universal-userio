use super::*;

fn legacy_account(path: &Path, require_grant: bool) -> Result<Arc<AccountApp>> {
    let (db, notices) = database(path)?;
    let host_account = var("HOST_ACCOUNT")?;
    let account = var("ACCOUNT_REF")?;
    let fences = vec![
        claim::take(path, "host", &host_account)?,
        claim::take(path, "identity", &account)?,
    ];
    let account_app = Arc::new(AccountApp {
        client: http_client()?,
        host: format!("{}/v1/cloud", var("HOST_URL")?.trim_end_matches('/')),
        host_token: secret("HOST_TOKEN_FILE")?,
        host_account,
        account,
        sink: format!("{}/v1/messages", var("USERIO_URL")?.trim_end_matches('/')),
        inbound: secret("INBOUND_TOKEN_FILE")?,
        auth: format!("Bearer {}", secret("CONNECTOR_TOKEN_FILE")?),
        grant: Mutex::new(V::Null),
        claims: Mutex::new(db),
        notices: Mutex::new(notices),
        linked: false,
        stopped: AtomicBool::new(false),
        reader_fences: fences,
        requests: Arc::default(),
    });
    // Standalone mode keeps its previous startup check. When discovery is
    // enabled the pinned account obtains its grant in its own worker.
    if require_grant {
        account_app.refresh(None)?;
    }
    let renewal = account_app.clone();
    thread::spawn(move || loop {
        thread::sleep(Duration::from_secs(10));
        if renewal.refresh(None).is_err() {
            eprintln!("grant renewal unavailable");
        }
    });
    let stream = account_app.clone();
    thread::spawn(move || loop {
        if stream.poll().is_err() {
            eprintln!("stream paused; cursor retained");
            thread::sleep(Duration::from_secs(1));
        }
    });
    Ok(account_app)
}

fn dispatch(app: Arc<AccountApp>, mut req: Request, path: String) {
    let Some(place) = links::Place::take(&app.requests, 4) else {
        reply(req, 503, V::Null);
        return;
    };
    thread::spawn(move || {
        let _place = place;
        let (status, body) = app.answer_with_route(&mut req, &path, true);
        reply(req, status, body);
    });
}

pub(super) fn run() -> Result<()> {
    let server = Server::http(("127.0.0.1", var("PORT")?.parse::<u16>()?))
        .map_err(|_| anyhow::anyhow!("bind"))?;
    if var("LINK_SECRET_FILE").is_ok() {
        return links::run(server);
    }

    let broker = settings::broker()?;
    let claims = std::path::PathBuf::from(var("CLAIMS")?);
    let legacy = if broker.is_none() || var("HOST_ACCOUNT").is_ok() || var("ACCOUNT_REF").is_ok() {
        Some(legacy_account(&claims, broker.is_none())?)
    } else {
        database(&claims)?;
        None
    };
    let routes = discovery::Routes::default();
    if let Some(broker) = broker {
        let runtime = Arc::new(lifecycle::Runtime {
            broker,
            claims,
            host: format!("{}/v1/cloud", var("HOST_URL")?.trim_end_matches('/')),
            host_token: secret("HOST_TOKEN_FILE")?,
            userio: var("USERIO_URL")?.trim_end_matches('/').into(),
            registration_token: secret("USERIO_REGISTRATION_TOKEN_FILE")?,
            client: http_client()?,
        });
        let (discovered, pinned) = (
            routes.clone(),
            legacy.as_ref().map(|app| app.host_account.clone()),
        );
        thread::spawn(move || discovery::watch(runtime, discovered, pinned));
    }
    for req in server.incoming_requests() {
        let path = req.url().to_owned();
        if let Some((id, suffix)) = path
            .strip_prefix("/accounts/")
            .and_then(|path| path.split_once('/'))
        {
            let app = routes.lock().unwrap().get(id).cloned();
            if let Some(app) = app {
                let path = format!("/{suffix}");
                dispatch(app, req, path);
            } else {
                reply(req, 404, V::Null);
            }
        } else if let Some(app) = &legacy {
            dispatch(app.clone(), req, path);
        } else {
            reply(req, 404, V::Null);
        }
    }
    Ok(())
}
