//! Private connector-v1 DTO glue for the existing account-bound VK history
//! adapter. The caller MUST already own the real connector/account admission
//! and provider/cursor/peer binding. Nothing here obtains a connector, reads
//! credentials, dispatches effects, changes scope, or activates a route.
use crate::vk_captured_adapter::{
    finish_history_page, history_target, HistoryRefreshTarget, VkProjectionError,
};
use serde_json::{json, Value};

#[derive(Debug)]
pub(crate) struct PreparedVkRefresh<'a> {
    request_id: &'a str,
    bound_account_ref: &'a str,
    target: HistoryRefreshTarget<'a>,
}

impl PreparedVkRefresh<'_> {
    pub fn target(&self) -> &HistoryRefreshTarget<'_> {
        &self.target
    }
}

fn invalid_request(request: &Value) -> Value {
    // Match VKHistoryConnector.execute's exact legacy invalid-request
    // envelope, including its raw request_id value on malformed input.
    json!({
        "version": 1,
        "request_id": request.get("request_id").unwrap_or(&Value::Null),
        "ok": false,
        "error": {"code":"invalid_request"},
    })
}

/// Shape and existing connector-bound account equality only. The bound
/// account_ref must come from the already-admitted connector, never from
/// this request. A successful shape parse is not an authorization receipt.
pub(crate) fn prepare_v1<'a>(
    request: &'a Value,
    bound_account_ref: &'a str,
) -> Result<PreparedVkRefresh<'a>, Value> {
    let bad = || invalid_request(request);
    if !request.is_object()
        || request["version"].as_i64() != Some(1)
        || request["operation"].as_str() != Some("history.refresh")
        || request["account_ref"].as_str() != Some(bound_account_ref)
    {
        return Err(bad());
    }
    let request_id = request["request_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| bad())?;
    let target = history_target(&request["input"]).map_err(|_| bad())?;
    Ok(PreparedVkRefresh { request_id, bound_account_ref, target })
}

/// The ordinary caller-owned read observation. It is not created by this
/// module and is not an authentication/authority witness. Preserve the
/// exact request/account/conversation association when assembling the reply.
pub(crate) struct ObservedVkRefresh<'a> {
    pub request_id: &'a str,
    pub bound_account_ref: &'a str,
    pub conversation_id: &'a str,
    pub observed_row_count: usize,
    /// Already-admitted/current legacy projections in window order.
    pub projected_items: &'a [Value],
    /// Existing caller-validated opaque cursor, not interpreted here.
    pub next_cursor: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum VkFinishError {
    WrongObservation,
    InvalidPage(VkProjectionError),
}

/// Emit the exact success envelope after the caller's existing read. No
/// success is constructed from a mismatched or incomplete observation.
pub(crate) fn finish_v1(
    prepared: PreparedVkRefresh<'_>,
    observation: ObservedVkRefresh<'_>,
) -> Result<Value, VkFinishError> {
    if prepared.request_id != observation.request_id
        || prepared.bound_account_ref != observation.bound_account_ref
        || prepared.target.conversation_id != observation.conversation_id
    {
        return Err(VkFinishError::WrongObservation);
    }
    let page = finish_history_page(
        &prepared.target,
        observation.observed_row_count,
        observation.projected_items,
        observation.next_cursor,
    )
    .map_err(VkFinishError::InvalidPage)?;
    Ok(json!({
        "version":1,
        "request_id":prepared.request_id,
        "ok":true,
        "result":page,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Value {
        json!({"version":1,"request_id":"r","operation":"history.refresh",
            "account_ref":"synthetic-vk",
            "input":{"conversation_id":"synthetic-room","limit":2,"cursor":""}})
    }

    fn observe<'a>(items: &'a [Value]) -> ObservedVkRefresh<'a> {
        ObservedVkRefresh {
            request_id:"r", bound_account_ref:"synthetic-vk",
            conversation_id:"synthetic-room", observed_row_count:3,
            projected_items:items, next_cursor:"opaque-next"
        }
    }

    #[test]
    fn exact_existing_request_and_response_envelope() {
        let request = request();
        let prepared = prepare_v1(&request, "synthetic-vk").unwrap();
        assert_eq!(prepared.target().window(3).selected_indices, vec![1,0]);
        let items = [json!({"text":"first"}),json!({"text":"second"})];
        assert_eq!(
            finish_v1(prepared, observe(&items)).unwrap(),
            json!({"version":1,"request_id":"r","ok":true,"result":{
                "messages":items,"next_cursor":"opaque-next","partial":true,
                "more_stored":false,"page_limit":2}})
        );
    }

    #[test]
    fn malformed_dto_retains_legacy_invalid_request_shape() {
        for (request, request_id) in [
            (Value::Null,Value::Null),
            (json!({"version":1,"request_id":7,"operation":"history.refresh"}),json!(7)),
            (json!({"version":true,"request_id":"r"}),json!("r")),
            (json!({"version":1,"request_id":"r","operation":"history.refresh",
                "account_ref":"unrelated","input":{"conversation_id":"synthetic-room","limit":2,"cursor":""}}),json!("r")),
            (json!({"version":1,"request_id":"r","operation":"history.refresh",
                "account_ref":"synthetic-vk","input":{"conversation_id":"synthetic-room","limit":2,"cursor":"","extra":0}}),json!("r")),
        ] {
            assert_eq!(prepare_v1(&request,"synthetic-vk").unwrap_err(),
                json!({"version":1,"request_id":request_id,"ok":false,"error":{"code":"invalid_request"}}));
        }
    }

    #[test]
    fn no_cross_request_success_or_missing_page_success() {
        let request=request();
        let items=[json!({"text":"first"}),json!({"text":"second"})];
        let mut wrong=observe(&items);
        wrong.request_id="different";
        assert_eq!(finish_v1(prepare_v1(&request,"synthetic-vk").unwrap(),wrong),Err(VkFinishError::WrongObservation));
        let mut wrong=observe(&items);
        wrong.bound_account_ref="different";
        assert_eq!(finish_v1(prepare_v1(&request,"synthetic-vk").unwrap(),wrong),Err(VkFinishError::WrongObservation));
        let mut wrong=observe(&items);
        wrong.conversation_id="different";
        assert_eq!(finish_v1(prepare_v1(&request,"synthetic-vk").unwrap(),wrong),Err(VkFinishError::WrongObservation));
        let wrong=observe(&[]);
        assert_eq!(
            finish_v1(prepare_v1(&request,"synthetic-vk").unwrap(),wrong),
            Err(VkFinishError::InvalidPage(VkProjectionError::InconsistentHistoryPage))
        );
    }
}
