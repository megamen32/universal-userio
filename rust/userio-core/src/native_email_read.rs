//! Transport-independent native Email/IMAP read adapter entrypoint.
//!
//! The embedding runtime must supply its existing already-selected,
//! authorized mailbox read port. This handle cannot discover an account,
//! construct authority, open a provider connection or perform a write.
//! The peer in a history/message request is the existing SDK display
//! selector within that bound mailbox, not an authorization proof.

use crate::mail_read_sdk_bridge::read_email_sdk;
use serde_json::Value;

pub use crate::email_read_adapter::{
    AttachmentDisplay, EmailHistoryRow, EmailOneRequest, EmailPageRequest, EmailReadEffects,
};
pub use crate::mail_read_sdk_bridge::{EmailSdkError, EmailSdkRead};

/// A borrowed read port for one caller-selected mailbox.
///
/// An absent runtime binding cannot produce an adapter or an empty
/// successful response. The existing typed port remains responsible for
/// obtaining decoded rows; only the common SDK read projection runs here.
pub struct NativeEmailRead<'port, E: EmailReadEffects<Date = String>> {
    port: &'port mut E,
}

impl<'port, E: EmailReadEffects<Date = String>> NativeEmailRead<'port, E> {
    pub fn from_existing_port(port: Option<&'port mut E>) -> Result<Self, EmailSdkError<E::Error>> {
        port.map(|port| Self { port }).ok_or(EmailSdkError::Unbound)
    }

    /// The existing SDK read request and JSON response shape, without a
    /// provider-specific transport, alternate evaluator or write capability.
    pub fn execute(&mut self, request: EmailSdkRead<'_>) -> Result<Value, EmailSdkError<E::Error>> {
        read_email_sdk(Some(&mut *self.port), request)
    }
}
