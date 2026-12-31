//! Shared strict certificate-only Gmail TLS context and conservative public address guard.
//! No default root merge, custom verifier, host dial or credential source.
use rustls::{
    pki_types::{pem::PemObject, CertificateDer},
    ClientConfig, RootCertStore,
};
use std::{net::IpAddr, sync::Arc};
const MAX_CA_BYTES: usize = 4 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TlsContextError {
    Configuration,
    TooLarge,
}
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
pub(crate) fn selected_tls_config(bytes: &[u8]) -> Result<Arc<ClientConfig>, TlsContextError> {
    if bytes.is_empty() {
        return Err(TlsContextError::Configuration);
    }
    if bytes.len() > MAX_CA_BYTES {
        return Err(TlsContextError::TooLarge);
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
            None => return Err(TlsContextError::Configuration),
            Some(begin) if line == b"-----END CERTIFICATE-----" => {
                if !has_body {
                    return Err(TlsContextError::Configuration);
                }
                let cert = CertificateDer::from_pem_slice(&bytes[begin..end])
                    .map_err(|_| TlsContextError::Configuration)?;
                // Strict add (never add_parsable_certificates which silently
                // ignores failure and can log DER). No platform/webpki roots
                // are appended; configured CA is the only trust store.
                roots
                    .add(cert)
                    .map_err(|_| TlsContextError::Configuration)?;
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
            Some(_) => return Err(TlsContextError::Configuration),
        }
        position = end;
    }
    if start.is_some() {
        return Err(TlsContextError::Configuration);
    }
    if roots.is_empty() {
        return Err(TlsContextError::Configuration);
    }
    // Exact already-pinned ring provider and standard safe TLS versions;
    // no custom verifier, insecure flag, client auth or global provider
    // mutation. This constructs only ClientConfig, not an agent/connection.
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| TlsContextError::Configuration)?
            .with_root_certificates(roots)
            .with_no_client_auth();
    Ok(Arc::new(config))
}

pub(crate) fn public_address(ip: IpAddr) -> bool {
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
