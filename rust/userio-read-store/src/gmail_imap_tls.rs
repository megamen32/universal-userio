//! Fixed Gmail TLS connector. Only an explicit selected CA-only bundle
//! can construct this native transport. Path custody/equivalence of the
//! legacy OpenSSL roots is a separate producer, not proved by these bytes.
use super::{GmailImapSession, ImapError, SelectedGmailIdentity, GMAIL_HOST, GMAIL_PORT};
use crate::gmail_tls_context::public_address;
use rustls::{pki_types::ServerName, ClientConfig, ClientConnection, StreamOwned};
use std::{
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant},
};
const TIMEOUT: Duration = Duration::from_secs(12);
pub(super) fn selected_tls_config(bytes: &[u8]) -> Result<Arc<ClientConfig>, ImapError> {
    crate::gmail_tls_context::selected_tls_config(bytes).map_err(|error| match error {
        crate::gmail_tls_context::TlsContextError::Configuration => ImapError::Configuration,
        crate::gmail_tls_context::TlsContextError::TooLarge => ImapError::TooLarge,
    })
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
