//! Converts a GramJS/Telethon string session into the connector's confirmed
//! SQLite session. This is the owner-directed cutover: the old service is
//! stopped first, then each session is converted once and the new process
//! starts as the single owner. Format reference: the installed gramjs
//! `telegram/sessions/StringSession.js` — version char `1`, standard base64,
//! then one dc byte, the address (a 4-byte IPv4 in the 352-char Telethon
//! layout, otherwise a 2-byte BE length plus the address bytes), a 2-byte BE
//! port and the auth key. The user id is not part of the string, so the
//! configured account id is cached as the self peer and the live identity is
//! proven by the service on first connect.

use grammers_session::{Session, SessionData, storages::SqliteSession};
use grammers_session::types::PeerInfo;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub(crate) struct Converted { pub dc_id: u8, pub auth_key: [u8; 256] }

pub(crate) fn decode_string_session(input: &str) -> Result<Converted, &'static str> {
    use base64::Engine;
    let payload = input.strip_prefix('1').ok_or("unsupported session version")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(payload.trim().as_bytes()).map_err(|_| "session is not base64")?;
    let dc_id = *bytes.first().ok_or("session truncated")?;
    let mut rest = if payload.trim().len() == 352 {
        bytes.get(1..5).ok_or("session truncated")?.to_vec().into_iter().skip(0).collect::<Vec<u8>>();
        5usize
    } else {
        let len = u16::from_be_bytes(bytes.get(1..3).ok_or("session truncated")?.try_into().map_err(|_| "session truncated")?) as usize;
        if len > 100 { 1 + 2 + 16 } else { 1 + 2 + len }
    };
    if bytes.len() < rest + 2 { return Err("session truncated"); }
    let _port = u16::from_be_bytes(bytes[rest..rest + 2].try_into().map_err(|_| "session truncated")?);
    rest += 2;
    let key = bytes.get(rest..).ok_or("session truncated")?;
    if key.len() != 256 { return Err("auth key size unexpected"); }
    let _ = &mut rest;
    Ok(Converted { dc_id, auth_key: key.try_into().map_err(|_| "auth key size unexpected")? })
}

fn prepare_target(out_dir: &Path, account: &str, replace: bool) -> Result<(PathBuf, PathBuf), &'static str> {
    let metadata = std::fs::symlink_metadata(out_dir).map_err(|_| "output directory unavailable")?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 { return Err("output directory unsafe"); }
    let target = out_dir.join(format!("confirmed-{}.sqlite", crate::native::hash(account.as_bytes())));
    if target.exists() && !replace { return Err("confirmed session already exists"); }
    Ok((target, out_dir.join(format!("incoming-{}.sqlite", crate::native::hash(account.as_bytes())))))
}

pub(crate) fn convert_file(input: &Path, account: &str, out_dir: &Path, replace: bool) -> Result<PathBuf, &'static str> {
    let id = account.strip_prefix("telegram:").and_then(|v| v.parse::<i64>().ok()).filter(|v| *v > 0).ok_or("invalid account")?;
    let session = std::fs::read_to_string(input).map_err(|_| "session file unavailable")?;
    let converted = decode_string_session(&session)?;
    let (target, incoming) = prepare_target(out_dir, account, replace)?;
    let _ = std::fs::remove_file(&incoming);
    let store_path = incoming.clone();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| "runtime unavailable")?;
    runtime.block_on((|| async move {
        let store = SqliteSession::open(&store_path).await.map_err(|_| "session store unavailable")?;
        let data = SessionData::default();
        let mut option = data.dc_options.get(&(converted.dc_id as i32)).ok_or("unknown datacenter")?.clone();
        option.auth_key = Some(converted.auth_key);
        store.set_home_dc_id(converted.dc_id as i32).await.map_err(|_| "session store unavailable")?;
        store.set_dc_option(&option).await.map_err(|_| "session store unavailable")?;
        store.cache_peer(PeerInfo::User { id, auth: None, bot: Some(false), is_self: Some(true) }).await.map_err(|_| "session store unavailable")?;
        Ok::<(), &'static str>(())
    })())?;
    {
        // Fold the WAL into the main file: the confirmed session must be a
        // self-contained file for release checksums and read-only consumers.
        let db = rusqlite::Connection::open(&incoming).map_err(|_| "session store unavailable")?;
        db.pragma_update(None, "wal_checkpoint", "TRUNCATE").map_err(|_| "session store unavailable")?;
    }
    std::fs::set_permissions(&incoming, std::fs::Permissions::from_mode(0o600)).map_err(|_| "permissions unavailable")?;
    std::fs::rename(&incoming, &target).map_err(|_| "commit failed")?;
    Ok(target)
}

const USAGE: &str = "usage: convert-session --in FILE --account telegram:ID --out-dir DIR [--replace]";

pub fn run(mut args: std::env::ArgsOs) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut input = None; let mut account = None; let mut out_dir = None; let mut replace = false;
    while let Some(name) = args.next() {
        match name.to_string_lossy().as_ref() {
            "--in" => input = Some(args.next().ok_or(USAGE)?),
            "--account" => account = Some(args.next().ok_or(USAGE)?),
            "--out-dir" => out_dir = Some(args.next().ok_or(USAGE)?),
            "--replace" => replace = true,
            _ => return Err(USAGE.into()),
        }
    }
    let (input, account, out_dir) = match (input, account, out_dir) {
        (Some(i), Some(a), Some(o)) => (i, a, o),
        _ => return Err(USAGE.into()),
    };
    let (input, account, out_dir) = (input.to_string_lossy().into_owned(), account.to_string_lossy().into_owned(), out_dir.to_string_lossy().into_owned());
    let target = convert_file(Path::new(&input), &account, Path::new(&out_dir), replace)?;
    println!("converted {account}: {}", target.display());
    Ok(())
}
