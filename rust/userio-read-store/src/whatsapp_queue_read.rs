//! Existing WhatsApp SDK stateful queue-read contract with native stable IDs.
//! Its caller must supply the already selected bridge transport. A read drains
//! that queue once and cannot be substituted with ordinary stored history.
//! This module does not select/configure a provider, add a route, or grant access.
use userio_core::{read_whatsapp, WhatsAppReadChannel};
pub use userio_core::{
    WhatsAppBridgeDrain, WhatsAppReadError, WhatsAppSdkChatId, WhatsAppSdkReadRequest,
    WhatsAppSdkReadResult,
};

fn sdk_ref(opaque_id: &str) -> Option<u64> {
    Some(crate::sms_read_adapter::stable_ref_id(opaque_id))
}

/// Own one legacy inbox for the lifetime of the existing bound transport.
/// Do not construct a fresh inbox for each SDK read, or replay a failed drain.
pub struct NativeWhatsAppQueueRead<T> {
    channel: WhatsAppReadChannel<T, fn(&str) -> Option<u64>>,
}

impl<T: WhatsAppBridgeDrain> NativeWhatsAppQueueRead<T> {
    pub fn from_existing_transport(transport: T) -> Self {
        Self { channel: WhatsAppReadChannel::new(transport, sdk_ref) }
    }

    pub fn read(&mut self, request: WhatsAppSdkReadRequest)
        -> Result<WhatsAppSdkReadResult, WhatsAppReadError<T::Error>>
    {
        read_whatsapp(&mut self.channel, request)
    }
}
