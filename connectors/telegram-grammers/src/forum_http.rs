//! v1 HTTP execute for `forum_topics.list` and `forum_topics.create`.
//! Refusals carry `effect: none` and a stable `reason` the caller can show.
use crate::server::VerifiedOwner;
use crate::store::Config;
use serde_json::{json, Value};

pub(crate) fn execute(
    config: &Config,
    id: &str,
    operation: &str,
    input: &Value,
    owner: Option<(&VerifiedOwner, &tokio::runtime::Runtime)>,
    ready: bool,
) -> Value {
    let error = |code: &str| json!({"version":1,"request_id":id,"ok":false,"error":{"code":code}});
    let create = operation == "forum_topics.create";
    let Some((owner, runtime)) = owner else { return error("unsupported_operation") };
    if !ready {
        return error("forbidden");
    }
    if !input.is_object() {
        return error("invalid_request");
    }
    let mut input = input.clone();
    input["request_id"] = json!(id);
    let scope = Config {
        db: config.db.clone(),
        user: config.user.clone(),
        account: config.account.clone(),
        token_file: String::new(),
    };
    let operation = if create { "forum_topics.create" } else { "forum_topics.list" };
    let (tx, rx) = tokio::sync::oneshot::channel();
    let command = crate::lifecycle::Command::ForumTopics(scope, operation, input, tx);
    if owner.watchdog_requests().try_send(command).is_err() {
        return error("unavailable");
    }
    match runtime.block_on(rx) {
        Ok(Ok(result)) => json!({"version":1,"request_id":id,"ok":true,"effect":"accepted","result":result}),
        Ok(Err(failure)) if failure.no_effect => {
            let mut details = json!({"code":failure.code,"effect":"none"});
            if let Some(reason) = failure.reason {
                details["reason"] = json!(reason);
            }
            if let Some(name) = failure.rpc_error {
                details["rpc_error"] = json!(name);
            }
            json!({"version":1,"request_id":id,"ok":false,"error":details})
        }
        Ok(Err(failure)) => error(failure.code),
        // After admission a create may have reached Telegram.
        Err(_) => error(if create { "unknown" } else { "unavailable" }),
    }
}
