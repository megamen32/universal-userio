//! Real fixed Gmail SMTP TLS upgrade. The plaintext stream carries only
//! greeting/EHLO/STARTTLS; no auth or message before the standard verified
//! same-stream TLS handshake. An actual selected protected CA/credential
//! publisher and admitted durable action caller are still required.
use super::{
    starttls_phase, submit_secure, PreparedSmtpReply, SelectedSmtpIdentity, SmtpError,
    SubmissionOutcome, SMTP_HOST, SMTP_PORT,
};
use crate::gmail_tls_context::{public_address, selected_tls_config};
use rustls::{pki_types::ServerName, ClientConnection, StreamOwned};
use std::{
    net::{TcpStream, ToSocketAddrs},
    time::{Duration, Instant},
};
const TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) fn submit_selected_gmail_tls(
    selected: &SelectedSmtpIdentity<'_>,
    draft: &PreparedSmtpReply<'_>,
    ca_pem: &[u8],
    verify: &mut impl FnMut() -> Result<(), SmtpError>,
) -> SubmissionOutcome {
    if verify().is_err() || !draft.matches(selected) {
        return SubmissionOutcome::NotSubmitted;
    }
    let Ok(config) = selected_tls_config(ca_pem) else {
        return SubmissionOutcome::NotSubmitted;
    };
    let Ok(server) = ServerName::try_from(SMTP_HOST) else {
        return SubmissionOutcome::NotSubmitted;
    };
    let Ok(addresses) = (SMTP_HOST, SMTP_PORT).to_socket_addrs() else {
        return SubmissionOutcome::NotSubmitted;
    };
    let addresses = addresses.collect::<Vec<_>>();
    if addresses.is_empty()
        || addresses.len() > 32
        || addresses.iter().any(|a| !public_address(a.ip()))
    {
        return SubmissionOutcome::NotSubmitted;
    }
    let deadline = Instant::now() + TIMEOUT;
    for address in addresses {
        if verify().is_err() {
            return SubmissionOutcome::NotSubmitted;
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        let Ok(stream) = TcpStream::connect_timeout(&address, remaining) else {
            continue;
        };
        if stream.set_read_timeout(Some(TIMEOUT)).is_err()
            || stream.set_write_timeout(Some(TIMEOUT)).is_err()
        {
            return SubmissionOutcome::NotSubmitted;
        }
        // No alternate address/retry once a protocol exchange has started.
        let Ok(mut stream) = starttls_phase(stream, verify) else {
            return SubmissionOutcome::NotSubmitted;
        };
        let Ok(mut connection) = ClientConnection::new(config.clone(), server.clone()) else {
            return SubmissionOutcome::NotSubmitted;
        };
        while connection.is_handshaking() {
            if verify().is_err() || connection.complete_io(&mut stream).is_err() {
                return SubmissionOutcome::NotSubmitted;
            }
        }
        if verify().is_err() {
            return SubmissionOutcome::NotSubmitted;
        }
        let secure = StreamOwned::new(connection, stream);
        return submit_secure(secure, selected, draft, verify).0;
    }
    SubmissionOutcome::NotSubmitted
}
