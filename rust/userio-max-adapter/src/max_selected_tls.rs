//! Exact certificate-only root context for explicitly retained MAX trust.
//! No default root merge, custom verifier, or network activity.
use rustls::{
    pki_types::{pem::PemObject, CertificateDer},
    ClientConfig, RootCertStore,
};
use std::sync::Arc;
pub(super) const MAX_CA_BYTES: usize = 4 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CaError {
    Empty,
    TooLarge,
    InvalidPem,
    InvalidCertificate,
    InvalidContext,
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
pub(super) fn selected_ca_config(bytes: &[u8]) -> Result<Arc<ClientConfig>, CaError> {
    use CaError::*;
    if bytes.is_empty() {
        return Err(Empty);
    }
    if bytes.len() > MAX_CA_BYTES {
        return Err(TooLarge);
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
            None => return Err(InvalidPem),
            Some(begin) if line == b"-----END CERTIFICATE-----" => {
                if !has_body {
                    return Err(InvalidPem);
                }
                let cert =
                    CertificateDer::from_pem_slice(&bytes[begin..end]).map_err(|_| InvalidPem)?;
                // Strict add (never add_parsable_certificates which silently
                // ignores failure and can log DER). No platform/webpki roots
                // are appended; configured CA is the only trust store.
                roots.add(cert).map_err(|_| InvalidCertificate)?;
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
            Some(_) => return Err(InvalidPem),
        }
        position = end;
    }
    if start.is_some() {
        return Err(InvalidPem);
    }
    if roots.is_empty() {
        return Err(Empty);
    }
    // Exact already-pinned ring provider and standard safe TLS versions;
    // no custom verifier, insecure flag, client auth or global provider
    // mutation. This constructs only ClientConfig, not an agent/connection.
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| InvalidContext)?
            .with_root_certificates(roots)
            .with_no_client_auth();
    Ok(Arc::new(config))
}
