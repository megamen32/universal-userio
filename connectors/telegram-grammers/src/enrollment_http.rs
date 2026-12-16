//! Browser-driven Telegram enrollment served by the connector process itself.
//! One process owns the session, the pending slot and the status, so no second
//! service can claim the same Telegram authorization.

use crate::account_page::check_browser;
use crate::enrollment::GuardedEnrollment;
use crate::store::Config;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tiny_http::{Header, Request, Response};

const LIFETIME: u64 = 600;

enum Mode { Fixture, Bot, Qr }

struct Slot {
    mode: Mode,
    enrollment: Option<GuardedEnrollment>,
    expires_at: u64,
    qr: Arc<Mutex<Option<String>>>,
    cancelled: Arc<AtomicBool>,
}

static SLOT: OnceLock<Mutex<Option<Slot>>> = OnceLock::new();
static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|v| v.as_secs()).unwrap_or(0) }
fn slot_cell() -> &'static Mutex<Option<Slot>> { SLOT.get_or_init(|| Mutex::new(None)) }
fn runtime() -> &'static tokio::runtime::Runtime {
    // Multi-thread so a started QR task keeps polling between HTTP requests.
    RUNTIME.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("enrollment runtime"))
}

fn environment() -> Result<(PathBuf, opentele2_core::api::ApiProfile), u16> {
    crate::server::owner_environment().map_err(|_| 503)
}

fn confirmed(config: &Config, directory: &std::path::Path) -> bool {
    directory.join(format!("confirmed-{}.sqlite", crate::native::hash(config.account.as_bytes()))).exists()
}

fn pending_json(expires_at: u64, qr: &Arc<Mutex<Option<String>>>) -> Value {
    match qr.lock().ok().and_then(|qr| qr.clone()) {
        Some(url) => json!({"status":"pending","expires_at":expires_at,"qr":url}),
        None => json!({"status":"pending","expires_at":expires_at}),
    }
}

fn state(config: &Config) -> Result<Value, u16> {
    let (directory, _) = environment()?;
    let cell = slot_cell().lock().map_err(|_| 503u16)?;
    if let Some(slot) = cell.as_ref().filter(|slot| now() < slot.expires_at) {
        return Ok(pending_json(slot.expires_at, &slot.qr));
    }
    Ok(if confirmed(config, &directory) { json!({"status":"connected"}) } else { json!({"status":"idle"}) })
}

fn stop(slot: &mut Slot) {
    slot.cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(enrollment) = slot.enrollment.as_mut() { enrollment.cancel(); }
}

fn begin(config: &Config) -> Result<Value, u16> {
    let (directory, profile) = environment()?;
    let moment = now();
    let mut cell = slot_cell().lock().map_err(|_| 503u16)?;
    if let Some(slot) = cell.as_mut() {
        // Idempotent: one browser, one slot; a refresh never spawns a second attempt.
        if moment < slot.expires_at { return Ok(pending_json(slot.expires_at, &slot.qr)); }
        stop(slot);
        *cell = None;
    }
    let enrollment = runtime().block_on(GuardedEnrollment::begin(&directory, &config.account, moment, LIFETIME)).map_err(|_| 503u16)?;
    let expires_at = moment + LIFETIME;
    let qr: Arc<Mutex<Option<String>>> = Default::default();
    let cancelled: Arc<AtomicBool> = Default::default();
    let (mode, kept) = if std::env::var_os("USERIO_TEST_ENROLLMENT").is_some_and(|v| v == "1") {
        // Fixture completion only; production release configuration forbids this variable.
        (Mode::Fixture, Some(enrollment))
    } else if std::env::var_os("USERIO_CONNECTOR_BOT_TOKEN_FILE").is_some() {
        (Mode::Bot, Some(enrollment))
    } else {
        // User account: the QR task runs in the background and commits on success.
        let mut enrollment = enrollment;
        let challenge = enrollment.challenge();
        let answer = enrollment.answer(&config.account, &challenge, moment).map_err(|_| 503u16)?;
        let bound = answer.bind(profile).map_err(|_| 503u16)?;
        bound.authenticate_qr(Arc::clone(&qr), Arc::clone(&cancelled));
        (Mode::Qr, None)
    };
    *cell = Some(Slot { mode, enrollment: kept, expires_at, qr, cancelled });
    Ok(pending_json(expires_at, &cell.as_ref().unwrap().qr))
}

fn cancel() -> Result<Value, u16> {
    if let Ok(mut cell) = slot_cell().lock() {
        if let Some(slot) = cell.as_mut() { stop(slot); *cell = None; }
    }
    Ok(json!({"status":"idle"}))
}

fn confirm(config: &Config) -> Result<Value, u16> {
    let (directory, profile) = environment()?;
    let moment = now();
    let answer = {
        let mut cell = slot_cell().lock().map_err(|_| 503u16)?;
        let Some(slot) = cell.as_mut() else { return Err(409) };
        if moment >= slot.expires_at { stop(slot); *cell = None; return Err(409u16); }
        if matches!(slot.mode, Mode::Qr) {
            // The QR task commits on its own; manual confirmation has nothing to add.
            return Ok(pending_json(slot.expires_at, &slot.qr));
        }
        let Some(enrollment) = slot.enrollment.as_mut() else { return Err(409) };
        let challenge = enrollment.challenge();
        let answer = enrollment.answer(&config.account, &challenge, moment).map_err(|_| 409u16)?;
        // The attempt consumes the slot whether it commits or fails.
        *cell = None;
        answer
    };
    if std::env::var_os("USERIO_TEST_ENROLLMENT").is_some_and(|v| v == "1") {
        // Fixture completion only; production release configuration forbids this variable.
        runtime().block_on(answer.commit_fixture()).map_err(|_| 503u16)?;
    } else {
        let path = std::env::var("USERIO_CONNECTOR_BOT_TOKEN_FILE").map_err(|_| 503u16)?;
        let token = std::fs::read_to_string(&path).map_err(|_| 503u16)?.trim().to_string();
        if token.is_empty() || token.chars().any(char::is_whitespace) { return Err(503u16); }
        let bound = answer.bind(profile).map_err(|_| 503u16)?;
        runtime().block_on(bound.authenticate_bot(token)).map_err(|_| 503u16)?;
    }
    if !confirmed(config, &directory) { return Err(503u16); }
    Ok(json!({"status":"connected"}))
}

pub(crate) fn route(request: Request, config: &Config) {
    // nginx strips the /telegram-qr/ prefix; keep both forms as one contract.
    let path = match request.url() {
        "/telegram-qr/status" => "/state",
        "/telegram-qr/new" => "/new",
        "/telegram-qr/cancel" | "/telegram-qr/remove" => "/remove",
        "/telegram-qr/confirm" => "/confirm",
        other => other,
    };
    let result = match check_browser(&request, &config.user) {
        Err(code) => Err(code),
        Ok(()) => match (request.method().as_str(), path) {
            ("GET", "/state") => state(config),
            ("POST", "/new") => begin(config),
            ("POST", "/remove") => cancel(),
            ("POST", "/confirm") | ("POST", "/bot/reconnect") => confirm(config),
            _ => Err(404),
        },
    };
    let (status, body) = result.map(|value| (200u16, value)).unwrap_or_else(|code| (code, json!({"error": match code {
        401 => "unauthorized", 403 => "forbidden", 404 => "not_found", 409 => "enrollment_unavailable", _ => "unavailable",
    }})));
    let response = Response::from_string(body.to_string()).with_status_code(status)
        .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
        .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
    let _ = request.respond(response);
}
