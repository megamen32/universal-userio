//! Private connector-v1 DTO glue for the existing account-bound VK history
//! adapter. The caller MUST already own the real connector/account admission
//! and provider/cursor/peer binding. Nothing here obtains a connector, reads
//! credentials, dispatches effects, changes scope, or activates a route.
use crate::vk_captured_adapter::{
    finish_history_page, history_target, HistoryRefreshTarget, VkProjectionError,
};
use serde_json::{json, Value};
#[path = "vk_personal_history_cursor.rs"]
mod personal_cursor;
pub(crate) use personal_cursor::VkCursorError;
use personal_cursor::VkPersonalCursor;

#[derive(Debug)]
pub(crate) struct PreparedVkRefresh<'a> {
    request_id: &'a str,
    bound_account_ref: &'a str,
    target: HistoryRefreshTarget<'a>,
}

impl<'a> PreparedVkRefresh<'a> {
    pub fn target(&self) -> &HistoryRefreshTarget<'_> {
        &self.target
    }

    /// The actual admitted conversation must supply the peer; never derive
    /// the provider request scope from the cursor supplied by the caller.
    pub(crate) fn bind_peer(
        self,
        bound_peer_ref: &'a str,
    ) -> Result<PreparedVkPage<'a>, VkCursorError> {
        let cursor = VkPersonalCursor::prepare(
            self.bound_account_ref,
            bound_peer_ref,
            self.target.conversation_id,
            self.target.limit,
            self.target.cursor,
        )?;
        Ok(PreparedVkPage {
            request: self,
            cursor,
        })
    }
}

pub(crate) struct PreparedVkPage<'a> {
    request: PreparedVkRefresh<'a>,
    cursor: VkPersonalCursor<'a>,
}

impl PreparedVkPage<'_> {
    pub(crate) fn offset(&self) -> u64 {
        self.cursor.offset()
    }
    pub(crate) fn provider_count(&self) -> u8 {
        self.cursor.provider_count()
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
    Ok(PreparedVkRefresh {
        request_id,
        bound_account_ref,
        target,
    })
}

/// The ordinary caller-owned read observation. It is not created by this
/// module and is not an authentication/authority witness. Preserve the
/// exact request/account/conversation association when assembling the reply.
pub(crate) struct ObservedVkRefresh<'a> {
    pub request_id: &'a str,
    pub bound_account_ref: &'a str,
    pub conversation_id: &'a str,
    pub bound_peer_ref: &'a str,
    pub observed_offset: u64,
    pub observed_row_count: usize,
    /// Already-admitted/current legacy projections in window order.
    pub projected_items: &'a [Value],
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum VkFinishError {
    WrongObservation,
    InvalidPage(VkProjectionError),
    InvalidCursor(VkCursorError),
}

/// Emit the exact success envelope after the caller's existing read. No
/// success is constructed from a mismatched or incomplete observation.
pub(crate) fn finish_v1(
    prepared: PreparedVkPage<'_>,
    observation: ObservedVkRefresh<'_>,
) -> Result<Value, VkFinishError> {
    let request = &prepared.request;
    if request.request_id != observation.request_id
        || request.bound_account_ref != observation.bound_account_ref
        || request.target.conversation_id != observation.conversation_id
        || prepared.cursor.peer() != observation.bound_peer_ref
        || prepared.offset() != observation.observed_offset
    {
        return Err(VkFinishError::WrongObservation);
    }
    let next_cursor = prepared
        .cursor
        .next_cursor(observation.observed_row_count)
        .map_err(VkFinishError::InvalidCursor)?;
    let page = finish_history_page(
        &request.target,
        observation.observed_row_count,
        observation.projected_items,
        &next_cursor,
    )
    .map_err(VkFinishError::InvalidPage)?;
    Ok(json!({
        "version":1,
        "request_id":request.request_id,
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
            request_id: "r",
            bound_account_ref: "synthetic-vk",
            conversation_id: "synthetic-room",
            bound_peer_ref: "111",
            observed_offset: 0,
            observed_row_count: 3,
            projected_items: items,
        }
    }

    #[test]
    fn exact_existing_request_and_response_envelope() {
        let request = request();
        let prepared = prepare_v1(&request, "synthetic-vk").unwrap();
        assert_eq!(prepared.target().window(3).selected_indices, vec![1, 0]);
        let items = [json!({"text":"first"}), json!({"text":"second"})];
        assert_eq!(
            finish_v1(prepared.bind_peer("111").unwrap(), observe(&items)).unwrap(),
            json!({"version":1,"request_id":"r","ok":true,"result":{
                "messages":items,"next_cursor":"eyJhY2NvdW50X3JlZiI6ICJzeW50aGV0aWMtdmsiLCAicGVlcl9pZCI6ICIxMTEiLCAiY29udmVyc2F0aW9uX2lkIjogInN5bnRoZXRpYy1yb29tIiwgIm9mZnNldCI6IDJ9","partial":true,
                "more_stored":false,"page_limit":2}})
        );
    }

    #[test]
    fn malformed_dto_retains_legacy_invalid_request_shape() {
        for (request, request_id) in [
            (Value::Null, Value::Null),
            (
                json!({"version":1,"request_id":7,"operation":"history.refresh"}),
                json!(7),
            ),
            (json!({"version":true,"request_id":"r"}), json!("r")),
            (
                json!({"version":1,"request_id":"r","operation":"history.refresh",
                "account_ref":"unrelated","input":{"conversation_id":"synthetic-room","limit":2,"cursor":""}}),
                json!("r"),
            ),
            (
                json!({"version":1,"request_id":"r","operation":"history.refresh",
                "account_ref":"synthetic-vk","input":{"conversation_id":"synthetic-room","limit":2,"cursor":"","extra":0}}),
                json!("r"),
            ),
        ] {
            assert_eq!(
                prepare_v1(&request, "synthetic-vk").unwrap_err(),
                json!({"version":1,"request_id":request_id,"ok":false,"error":{"code":"invalid_request"}})
            );
        }
    }

    #[test]
    fn no_cross_request_success_or_missing_page_success() {
        let request = request();
        let items = [json!({"text":"first"}), json!({"text":"second"})];
        let mut wrong = observe(&items);
        wrong.request_id = "different";
        assert_eq!(
            finish_v1(
                prepare_v1(&request, "synthetic-vk")
                    .unwrap()
                    .bind_peer("111")
                    .unwrap(),
                wrong
            ),
            Err(VkFinishError::WrongObservation)
        );
        let mut wrong = observe(&items);
        wrong.bound_account_ref = "different";
        assert_eq!(
            finish_v1(
                prepare_v1(&request, "synthetic-vk")
                    .unwrap()
                    .bind_peer("111")
                    .unwrap(),
                wrong
            ),
            Err(VkFinishError::WrongObservation)
        );
        let mut wrong = observe(&items);
        wrong.conversation_id = "different";
        assert_eq!(
            finish_v1(
                prepare_v1(&request, "synthetic-vk")
                    .unwrap()
                    .bind_peer("111")
                    .unwrap(),
                wrong
            ),
            Err(VkFinishError::WrongObservation)
        );
        let wrong = observe(&[]);
        assert_eq!(
            finish_v1(
                prepare_v1(&request, "synthetic-vk")
                    .unwrap()
                    .bind_peer("111")
                    .unwrap(),
                wrong
            ),
            Err(VkFinishError::InvalidPage(
                VkProjectionError::InconsistentHistoryPage
            ))
        );
    }

    #[test]
    fn exact_legacy_cursor_bytes_and_refusals() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/vk_personal_history_cursor.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let scope = &case["scope"];
            let account = scope["account_ref"].as_str().unwrap();
            let peer = scope["peer_id"].as_str().unwrap();
            let conversation = scope["conversation_id"].as_str().unwrap();
            let request = json!({"version":1,"request_id":"r","operation":"history.refresh",
                                 "account_ref":account,"input":{"conversation_id":conversation,"limit":case["limit"],"cursor":case["cursor"]}});
            let plan = prepare_v1(&request, account).unwrap().bind_peer(peer);
            let name = case["name"].as_str().unwrap();
            assert_eq!(plan.is_ok(), case["valid"] == true, "{name}");
            let Ok(plan) = plan else { continue };
            let offset = case["offset"].as_u64().unwrap();
            assert_eq!(plan.offset(), offset, "{name}");
            assert_eq!(
                u64::from(plan.provider_count()),
                case["provider_count"].as_u64().unwrap(),
                "{name}"
            );
            let raw_count = case["row_count"].as_u64().unwrap() as usize;
            let item_count = raw_count.min(usize::from(plan.provider_count() - 1));
            let items = (0..item_count)
                .rev()
                .map(|n| json!({"id":n}))
                .collect::<Vec<_>>();
            let observed = || ObservedVkRefresh {
                request_id: "r",
                bound_account_ref: account,
                conversation_id: conversation,
                bound_peer_ref: peer,
                observed_offset: offset,
                observed_row_count: raw_count,
                projected_items: &items,
            };
            let mut foreign = observed();
            foreign.bound_peer_ref = "999";
            assert!(finish_v1(
                prepare_v1(&request, account)
                    .unwrap()
                    .bind_peer(peer)
                    .unwrap(),
                foreign
            )
            .is_err());
            let mut wrong_offset = observed();
            wrong_offset.observed_offset += 1;
            assert!(finish_v1(
                prepare_v1(&request, account)
                    .unwrap()
                    .bind_peer(peer)
                    .unwrap(),
                wrong_offset
            )
            .is_err());
            let result = finish_v1(plan, observed()).unwrap();
            assert_eq!(
                result["result"]["next_cursor"], case["next_cursor"],
                "{name}"
            );
        }
    }
}
