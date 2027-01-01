//! The existing session-host opaque media_handle contract, only after the
//! retained stage's exact private voice queue claim and configured account.
//! No caller-selected endpoint, generic URL, download output or public route.
use super::super::super::super::voice_retry_download::{ClaimedVoiceDownload, DownloadError};
use super::RetainedRegistryEntry;
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{io::Read, time::Duration};

const DEFAULT_DOWNLOAD_BYTES: usize = 2 * 1024 * 1024;
const CAPABILITY_BYTES: usize = 2_000_000;

fn bounded(body: impl Read, limit: usize) -> Result<Value, DownloadError> {
    let mut raw = Vec::new();
    body.take(limit as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|_| DownloadError::Unavailable)?;
    if raw.len() > limit {
        return Err(DownloadError::Malformed);
    }
    serde_json::from_slice(&raw).map_err(|_| DownloadError::Malformed)
}
fn download_advertised(value: &Value) -> Result<(), DownloadError> {
    let caps = value["capabilities"]
        .as_array()
        .ok_or(DownloadError::Malformed)?;
    if value["version"].as_i64() != Some(1) || caps.iter().any(|v| v.as_str().is_none()) {
        return Err(DownloadError::Malformed);
    }
    if !caps.iter().any(|v| v.as_str() == Some("download")) {
        return Err(DownloadError::Refused);
    }
    Ok(())
}
fn decode_download(
    value: Value,
    rid: &str,
    maximum: usize,
    default_mime: &str,
) -> Result<(Vec<u8>, String), DownloadError> {
    if value["version"].as_i64() != Some(1)
        || value["request_id"].as_str() != Some(rid)
        || value["ok"].as_bool().is_none()
    {
        return Err(DownloadError::Malformed);
    }
    if value["ok"].as_bool() == Some(false) {
        return Err(DownloadError::Refused);
    }
    if value["effect"].as_str() != Some("accepted") || !value["result"].is_object() {
        return Err(DownloadError::Malformed);
    }
    let result = &value["result"];
    let file = result.get("content").unwrap_or(result);
    if !file.is_object() {
        return Err(DownloadError::Malformed);
    }
    let encoded = file["dataBase64"]
        .as_str()
        .filter(|v| !v.is_empty())
        .or_else(|| file["data_base64"].as_str())
        .ok_or(DownloadError::Malformed)?;
    if encoded.len() > 4 * ((maximum + 2) / 3) {
        return Err(DownloadError::Malformed);
    }
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| DownloadError::Malformed)?;
    if bytes.is_empty() || bytes.len() > maximum {
        return Err(DownloadError::Malformed);
    }
    let mime = file["mimeType"]
        .as_str()
        .filter(|v| !v.is_empty())
        .or_else(|| file["mime_type"].as_str().filter(|v| !v.is_empty()))
        .unwrap_or(default_mime);
    if !mime.starts_with("audio/")
        || mime.len() > 128
        || !mime.is_ascii()
        || mime.chars().any(char::is_control)
    {
        return Err(DownloadError::Malformed);
    }
    Ok((bytes, mime.into()))
}
fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(5))
        .redirects(0)
        .build()
}
fn response(
    value: Result<ureq::Response, ureq::Error>,
    limit: usize,
) -> Result<Value, DownloadError> {
    match value {
        Ok(reply) if (200..300).contains(&reply.status()) => bounded(reply.into_reader(), limit),
        Err(ureq::Error::Status(401 | 403, _)) => Err(DownloadError::Refused),
        _ => Err(DownloadError::Unavailable),
    }
}
fn request_id() -> Result<String, DownloadError> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| DownloadError::Custody)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
impl RetainedRegistryEntry<'_, '_, '_, '_> {
    pub(in super::super::super::super) fn download_claimed_voice(
        &self,
        claim: &ClaimedVoiceDownload,
        writer: &Connection,
    ) -> Result<(Vec<u8>, String), DownloadError> {
        let check = || {
            if claim.account() != self.account.row.id {
                return Err(DownloadError::Scope);
            }
            claim.recheck(self.account.store, self.account.owner, writer)?;
            self.recheck_same_entry(self.account, self.snapshot)
                .map_err(|_| DownloadError::Custody)
        };
        check()?;
        // Per-request protected token custody, independently refreshed for POST.
        let observed = {
            let config = self
                .prepare_fixed_http_config()
                .map_err(|_| DownloadError::Custody)?;
            check()?;
            response(
                agent()
                    .get(&format!("{}/v1/capabilities", config._base_endpoint))
                    .set("Content-Type", "application/json")
                    .set("Authorization", &format!("Bearer {}", config._token._value))
                    .call(),
                CAPABILITY_BYTES,
            )
        };
        check()?;
        download_advertised(&observed?)?;
        let config = self
            .prepare_fixed_http_config()
            .map_err(|_| DownloadError::Custody)?;
        // The existing automatic voice worker uses ordinary DEFAULT_HTTP_BYTES;
        // also honor the selected registration's possibly smaller bound.
        let maximum = usize::try_from(config._max_bytes)
            .map_err(|_| DownloadError::Malformed)?
            .min(DEFAULT_DOWNLOAD_BYTES);
        if maximum == 0 {
            return Err(DownloadError::Malformed);
        }
        let rid = request_id()?;
        let request=json!({"version":1,"request_id":rid,"operation":"download","account_ref":claim.account(),"input":{"media_handle":claim.handle()}}).to_string();
        check()?;
        let observed = response(
            agent()
                .post(&format!("{}/v1/execute", config._base_endpoint))
                .set("Content-Type", "application/json")
                .set("Authorization", &format!("Bearer {}", config._token._value))
                .send_string(&request),
            4 * ((maximum + 2) / 3) + 65536,
        );
        check()?;
        decode_download(observed?, &rid, maximum, claim.mime())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_download_requires_exact_receipt_and_provider_capability() {
        assert_eq!(
            download_advertised(&json!({"version":1,"capabilities":["history_page"]})),
            Err(DownloadError::Refused)
        );
        assert_eq!(
            download_advertised(&json!({"version":1,"capabilities":["download",3]})),
            Err(DownloadError::Malformed)
        );
        let accepted = json!({"version":1,"request_id":"r","ok":true,"effect":"accepted","result":{"content":{"dataBase64":"YXVkaW8=","mimeType":"audio/ogg"}}});
        assert_eq!(
            decode_download(accepted.clone(), "r", 5, "audio/ogg")
                .unwrap()
                .0,
            b"audio"
        );
        assert_eq!(
            decode_download(accepted.clone(), "wrong", 5, "audio/ogg"),
            Err(DownloadError::Malformed)
        );
        assert_eq!(
            decode_download(accepted.clone(), "r", 4, "audio/ogg"),
            Err(DownloadError::Malformed)
        );
        let mut no_effect = accepted.clone();
        no_effect["effect"] = json!("none");
        assert_eq!(
            decode_download(no_effect, "r", 5, "audio/ogg"),
            Err(DownloadError::Malformed)
        );
        let mut refused = accepted;
        refused["ok"] = json!(false);
        assert_eq!(
            decode_download(refused, "r", 5, "audio/ogg"),
            Err(DownloadError::Refused)
        );
        assert_eq!(bounded(&b"12345"[..], 4), Err(DownloadError::Malformed));
    }
}
