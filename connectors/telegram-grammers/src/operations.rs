use grammers_mtsender::InvocationError;
use grammers_tl_types::{enums, functions, types};
use opentele2_grammers::client::Invoker;

pub async fn history<I: Invoker>(invoker: &I, peer: enums::InputPeer, limit: i32) -> Result<enums::messages::Messages, InvocationError> {
    history_before(invoker, peer, limit, 0).await
}

pub(crate) async fn history_before<I: Invoker>(invoker: &I, peer: enums::InputPeer, limit: i32, before: i32) -> Result<enums::messages::Messages, InvocationError> {
    invoker.invoke(&functions::messages::GetHistory { peer, offset_id: before, offset_date: 0,
        add_offset: 0, limit, max_id: 0, min_id: 0, hash: 0 }).await
}

pub async fn message<I: Invoker>(invoker: &I, id: i32) -> Result<enums::messages::Messages, InvocationError> {
    invoker.invoke(&functions::messages::GetMessages { id: vec![enums::InputMessage::Id(types::InputMessageId { id })] }).await
}

pub async fn media<I: Invoker>(invoker: &I, location: enums::InputFileLocation, offset: i64, limit: i32) -> Result<enums::upload::File, InvocationError> {
    invoker.invoke(&functions::upload::GetFile { precise: false, cdn_supported: false, location, offset, limit }).await
}
