//! Fixed Gmail TLS connector. Only an explicit selected CA-only bundle
//! can construct this native transport. Path custody/equivalence of the
//! legacy OpenSSL roots is a separate producer, not proved by these bytes.
use super::{GmailImapSession, ImapError, SelectedGmailIdentity, GMAIL_HOST, GMAIL_PORT};
use rustls::{
    pki_types::{pem::PemObject, CertificateDer, ServerName},
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
};
use std::{
    net::{IpAddr, TcpStream, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant},
};
const MAX_CA_BYTES: usize = 4 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(12);
fn trim_ascii_line(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

fn only_ascii_whitespace(line: &[u8]) -> bool {
    line.iter().all(|b| b.is_ascii_whitespace())
}

/// Parse exactly certificate-only PEM, whitespace outside blocks, no
/// ignored extra sections, malformed DER or partial success. The pinned
/// PEM iterator can skip unrelated/unknown sections, so delimit each exact
/// block before passing it to the maintained parser. Refuse every failure.
pub(super) fn selected_tls_config(bytes: &[u8]) -> Result<Arc<ClientConfig>, ImapError> {
    if bytes.is_empty() {
        return Err(ImapError::Configuration);
    }
    if bytes.len() > MAX_CA_BYTES {
        return Err(ImapError::TooLarge);
    }
    let mut roots = RootCertStore::empty();
    let mut start = None;
    let mut has_body = false;
    let mut position = 0usize;
    for raw in bytes.split_inclusive(|b| *b == b'\n') {
        let line = trim_ascii_line(raw);
        let end = position + raw.len();
        match start {
            None if only_ascii_whitespace(line) => {}
            None if line == b"-----BEGIN CERTIFICATE-----" => {
                start = Some(position);
                has_body = false;
            }
            None => return Err(ImapError::Configuration),
            Some(begin) if line == b"-----END CERTIFICATE-----" => {
                if !has_body {
                    return Err(ImapError::Configuration);
                }
                let cert = CertificateDer::from_pem_slice(&bytes[begin..end])
                    .map_err(|_| ImapError::Configuration)?;
                // Strict add (never add_parsable_certificates which silently
                // ignores failure and can log DER). No platform/webpki roots
                // are appended; configured CA is the only trust store.
                roots.add(cert).map_err(|_| ImapError::Configuration)?;
                start = None;
                has_body = false;
            }
            Some(_)
                if !line.is_empty()
                    && line
                        .iter()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'+' | b'/' | b'=')) =>
            {
                has_body = true;
            }
            Some(_) => return Err(ImapError::Configuration),
        }
        position = end;
    }
    if start.is_some() {
        return Err(ImapError::Configuration);
    }
    if roots.is_empty() {
        return Err(ImapError::Configuration);
    }
    // Exact already-pinned ring provider and standard safe TLS versions;
    // no custom verifier, insecure flag, client auth or global provider
    // mutation. This constructs only ClientConfig, not an agent/connection.
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| ImapError::Configuration)?
            .with_root_certificates(roots)
            .with_no_client_auth();
    Ok(Arc::new(config))
}

fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_broadcast()
                && !v.is_documentation()
                && !v.is_multicast()
                && !v.is_unspecified()
                && a != 0
                && a < 224
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 192 && b == 0 && c == 0)
                && !(a == 198 && matches!(b, 18 | 19))
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            // Conservative globally routed subset, no local/transition or
            // documentation addresses. Do not silently dial private DNS.
            s[0] & 0xe000 == 0x2000
                && s[0] != 0x2002
                && !(s[0] == 0x2001 && (s[1] <= 0x01ff || s[1] == 0x0db8))
                && s[0] != 0x3fff
        }
    }
}
/// Real fixed TLS socket source, not a production account or TLS publisher.
/// The retained caller must prove selection of the exact legacy CA bundle
/// and empty alternate directory before giving these certificate-only bytes.
pub(crate) fn open_selected_gmail_tls(
    identity: &SelectedGmailIdentity<'_>,
    ca_pem: &[u8],
    verify: &mut impl FnMut() -> Result<(), ImapError>,
) -> Result<GmailImapSession<StreamOwned<ClientConnection, TcpStream>>, ImapError> {
    verify()?;
    let config = selected_tls_config(ca_pem)?;
    let server = ServerName::try_from(GMAIL_HOST).map_err(|_| ImapError::Configuration)?;
    let addresses = (GMAIL_HOST, GMAIL_PORT)
        .to_socket_addrs()
        .map_err(|_| ImapError::Transport)?
        .collect::<Vec<_>>();
    if addresses.is_empty()
        || addresses.len() > 32
        || addresses.iter().any(|a| !public_address(a.ip()))
    {
        return Err(ImapError::Configuration);
    }
    let deadline = Instant::now() + TIMEOUT;
    for address in addresses {
        verify()?;
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        if let Ok(stream) = TcpStream::connect_timeout(&address, remaining) {
            stream
                .set_read_timeout(Some(TIMEOUT))
                .map_err(|_| ImapError::Transport)?;
            stream
                .set_write_timeout(Some(TIMEOUT))
                .map_err(|_| ImapError::Transport)?;
            let connection = ClientConnection::new(config.clone(), server.clone())
                .map_err(|_| ImapError::Configuration)?;
            // No fallback after opening a selected connection and attempting
            // authentication. TLS standard peer and hostname verification.
            verify()?;
            return GmailImapSession::open_checked(
                StreamOwned::new(connection, stream),
                identity,
                verify,
            );
        }
    }
    Err(ImapError::Transport)
}
