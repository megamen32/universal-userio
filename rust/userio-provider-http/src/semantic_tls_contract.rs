//! Pure configured CA context construction for the existing rustls/ureq
//! pin graph. The bytes are not proof of path/owner custody: the internal
//! retained caller must prove a same-open protected CA read before invoking.
//! No default root merge, agent, request, TLS handshake, credentials or logs.
use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::{pem::PemObject, CertificateDer};
use std::sync::Arc;

pub const MAX_CONFIGURED_CA_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SemanticTlsConfigError {
    Empty,
    TooLarge,
    InvalidPem,
    InvalidCertificate,
    InvalidContext,
}

/// Opaque roots-only context for future internal provider transport.
/// No public ClientConfig getter, Debug, serialization, context installation,
/// agent or effect. Not a verified endpoint, custody receipt or handshake.
pub struct ConfiguredCaTlsContext {
    config: Arc<ClientConfig>,
    anchor_count: usize,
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
pub fn configured_ca_tls_context(
    bytes: &[u8],
) -> Result<ConfiguredCaTlsContext, SemanticTlsConfigError> {
    use SemanticTlsConfigError::*;
    if bytes.is_empty() {
        return Err(Empty);
    }
    if bytes.len() > MAX_CONFIGURED_CA_BYTES {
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
    let anchor_count = roots.len();
    // Exact already-pinned ring provider and standard safe TLS versions;
    // no custom verifier, insecure flag, client auth or global provider
    // mutation. This constructs only ClientConfig, not an agent/connection.
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| InvalidContext)?
            .with_root_certificates(roots)
            .with_no_client_auth();
    Ok(ConfiguredCaTlsContext {
        config: Arc::new(config),
        anchor_count,
    })
}

impl ConfiguredCaTlsContext {
    // Internal future provider transport adapter only. There is deliberately
    // no caller or actual Agent creation, and redirect handling remains
    // fixed disabled when the eventual reviewed transport applies it.
    pub(crate) fn apply_to_ureq_builder(&self, builder: ureq::AgentBuilder) -> ureq::AgentBuilder {
        builder.tls_config(Arc::clone(&self.config)).redirects(0)
    }
}

/// Non-executable builder transformation for the optional Linux candidate.
#[cfg(all(feature = "semantic-qdrant-keyed-reqwest", target_os = "linux"))]
pub enum KeyedHttpsTrust<'a> {
    DefaultAbsentCa,
    Configured(&'a ConfiguredCaTlsContext),
}

/// Exact same pinned rustls provider/roots; configured CA never merges default
/// roots. No client construction, network, token or endpoint is accepted.
#[cfg(all(feature = "semantic-qdrant-keyed-reqwest", target_os = "linux"))]
pub fn configure_keyed_reqwest_tls(
    builder: reqwest::blocking::ClientBuilder,
    trust: KeyedHttpsTrust<'_>,
) -> Result<reqwest::blocking::ClientBuilder, SemanticTlsConfigError> {
    let config = match trust {
        KeyedHttpsTrust::Configured(context) => (*context.config).clone(),
        KeyedHttpsTrust::DefaultAbsentCa => {
            let roots = RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|_| SemanticTlsConfigError::InvalidContext)?
                .with_root_certificates(roots)
                .with_no_client_auth()
        }
    };
    Ok(builder.tls_backend_preconfigured(config))
}

#[cfg(test)]
mod tests {
    use super::*;
    const CA: &[u8] = include_bytes!("../tests/fixtures/semantic_fictional_ca.pem");

    #[test]
    fn actual_pinned_context_constructs_only_fictional_configured_roots() {
        let context = configured_ca_tls_context(CA).unwrap();
        assert_eq!(context.anchor_count, 1);
        let mut two = CA.to_vec();
        two.extend_from_slice(b"\n");
        two.extend_from_slice(CA);
        assert_eq!(configured_ca_tls_context(&two).unwrap().anchor_count, 2);
        // Builder configuration only, no build(), call() or handshake.
        let _configured = context.apply_to_ureq_builder(ureq::AgentBuilder::new());
    }

    #[cfg(all(feature = "semantic-qdrant-keyed-reqwest", target_os = "linux"))]
    #[test]
    fn optional_candidate_accepts_only_selected_opaque_trust_as_builder() {
        let configured = configured_ca_tls_context(CA).unwrap();
        assert_eq!(configured.anchor_count, 1);
        assert!(configure_keyed_reqwest_tls(
            reqwest::blocking::Client::builder(),
            KeyedHttpsTrust::Configured(&configured),
        )
        .is_ok());
        assert!(configure_keyed_reqwest_tls(
            reqwest::blocking::Client::builder(),
            KeyedHttpsTrust::DefaultAbsentCa,
        )
        .is_ok());
        assert_eq!(configured.anchor_count, 1);
        // No Client::build(), network or TLS handshake.
    }

    #[test]
    fn reject_empty_malformed_unknown_sections_and_partial_bundle() {
        assert_eq!(
            configured_ca_tls_context(b"").err(),
            Some(SemanticTlsConfigError::Empty)
        );
        assert_eq!(
            configured_ca_tls_context(b" \n\t").err(),
            Some(SemanticTlsConfigError::Empty)
        );
        for invalid in [
            b"-----BEGIN CERTIFICATE-----\n".as_slice(),
            b"-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n",
            b"-----BEGIN CERTIFICATE-----\n!invalid\n-----END CERTIFICATE-----\n",
            b"-----BEGIN OTHER-----\nYWJj\n-----END OTHER-----\n",
        ] {
            assert_eq!(
                configured_ca_tls_context(invalid).err(),
                Some(SemanticTlsConfigError::InvalidPem)
            );
        }
        let invalid_der = b"-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n";
        assert_eq!(
            configured_ca_tls_context(invalid_der).err(),
            Some(SemanticTlsConfigError::InvalidCertificate)
        );
        let mut mixed = CA.to_vec();
        mixed.extend_from_slice(invalid_der);
        assert_eq!(
            configured_ca_tls_context(&mixed).err(),
            Some(SemanticTlsConfigError::InvalidCertificate)
        );
        let mut junk = CA.to_vec();
        junk.extend_from_slice(b"not another certificate");
        assert_eq!(
            configured_ca_tls_context(&junk).err(),
            Some(SemanticTlsConfigError::InvalidPem)
        );
    }

    #[test]
    fn supports_crlf_and_refuses_oversize() {
        let crlf = String::from_utf8(CA.to_vec())
            .unwrap()
            .replace("\n", "\r\n");
        assert_eq!(
            configured_ca_tls_context(crlf.as_bytes())
                .unwrap()
                .anchor_count,
            1
        );
        let oversized = vec![b' '; MAX_CONFIGURED_CA_BYTES + 1];
        assert_eq!(
            configured_ca_tls_context(&oversized).err(),
            Some(SemanticTlsConfigError::TooLarge)
        );
    }
}
