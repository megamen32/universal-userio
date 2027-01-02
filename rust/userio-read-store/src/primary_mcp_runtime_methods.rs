//! Real stateless primary MCP handshake and discovery for the implemented
//! native request subset. The caller must retain both verified principals;
//! this module never advertises an unimplemented writer, provider, resource
//! template or subscription. No opaque session or readiness claim is created.
//! The core's legacy mcp_control candidate requires proof of a complete
//! legacy handler registry. That proof is still absent. This explicit native
//! endpoint instead owns a finite, narrower advertised registry and never
//! feeds synthetic complete-family observations into the legacy candidate.
use super::{
    current_time, principal::PrimaryPrincipalPair, read_gate, unavailable, NativeReadReply,
    PrimaryReadTool, MODERN,
};
use crate::ReadStore;
use serde_json::{json, Value};
use userio_core::primary_mcp_arguments::reviewed_read_tool_descriptor;

const INSTRUCTIONS: &str = "UserIO reads user-owned conversations and exposes bounded message media to MCP tools. In lists of rows, fields without a value are left out, and a field with the same value in every row stands once beside the list, under <list name>_common, instead of in each row. This native endpoint exposes only its advertised read tools and resources; provider effects, writes and resource subscriptions are unavailable.";

fn server_info() -> Value {
    json!({"name":"universal-userio","version":"0.2.0"})
}

fn is_modern(request: &Value) -> bool {
    request
        .pointer("/params/_meta/io.modelcontextprotocol~1protocolVersion")
        .and_then(Value::as_str)
        == Some(MODERN)
}

fn paired_read_capability(
    store: &ReadStore,
    pair: &PrimaryPrincipalPair<'_, '_>,
) -> Result<bool, NativeReadReply> {
    if !store
        .connection
        .is_readonly("main")
        .map_err(|_| unavailable())?
    {
        return Err(unavailable());
    }
    let snapshot = store
        .connection
        .unchecked_transaction()
        .map_err(|_| unavailable())?;
    let result = (|| {
        let owner = pair.current_owner(store, current_time()?, None)?;
        let read = read_gate(&snapshot, &owner)?;
        if pair.current_owner(store, current_time()?, None)? != owner {
            return Err(unavailable());
        }
        Ok((owner, read))
    })();
    snapshot.rollback().map_err(|_| unavailable())?;
    let (owner, read) = result?;
    if pair.current_owner(store, current_time()?, None)? != owner
        || read_gate(&store.connection, &owner)? != read
        || pair.current_owner(store, current_time()?, None)? != owner
    {
        return Err(unavailable());
    }
    Ok(read)
}

fn tool_manifest(
    pair: &PrimaryPrincipalPair<'_, '_>,
    read: bool,
) -> Result<Value, NativeReadReply> {
    let ordered = [
        PrimaryReadTool::WorkspacePoll,
        PrimaryReadTool::WorkspaceClaimLog,
        PrimaryReadTool::WorkspaceExclusionsList,
        PrimaryReadTool::WorkspacePolicyGet,
        PrimaryReadTool::WorkspacePolicyChatsList,
        PrimaryReadTool::WorkspacePolicyEvaluate,
        PrimaryReadTool::Triage,
        PrimaryReadTool::ProfileShareList,
        PrimaryReadTool::ProfileShareAudit,
        PrimaryReadTool::DiagnosticRead,
    ];
    // Existing stored channel operations currently implement only strict
    // partial argument subsets; don't advertise those wider legacy schemas
    // until their actual provider and history contracts are implemented.
    let tools = ordered
        .into_iter()
        .filter(|&tool| {
            pair.accepts_tool(tool) && (read || matches!(tool, PrimaryReadTool::ProfileShareList | PrimaryReadTool::ProfileShareAudit))
        })
        .map(|tool| reviewed_read_tool_descriptor(tool.name()).map_err(|_| unavailable()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"tools":tools}))
}

fn result(request: &Value, mut body: Value, modern: bool, method: &str) -> NativeReadReply {
    if modern {
        body["resultType"] = json!("complete");
        body["_meta"] = json!({"io.modelcontextprotocol/serverInfo":server_info()});
        if matches!(
            method,
            "tools/list" | "resources/list" | "resources/templates/list" | "server/discover"
        ) {
            body["ttlMs"] = json!(300000);
            body["cacheScope"] = json!("private");
        }
    }
    NativeReadReply {
        status: 200,
        body: json!({"jsonrpc":"2.0","id":request["id"],"result":body}),
    }
}

fn method_error(request: &Value, status: u16, code: i32, message: &str) -> NativeReadReply {
    NativeReadReply {
        status,
        body: json!({"jsonrpc":"2.0","id":request["id"],
        "error":{"code":code,"message":message}}),
    }
}

pub(super) fn maybe_runtime_reply(
    store: &ReadStore,
    pair: &PrimaryPrincipalPair<'_, '_>,
    request: &Value,
) -> Result<Option<NativeReadReply>, NativeReadReply> {
    let method = request
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !matches!(
        method,
        "initialize"
            | "notifications/initialized"
            | "ping"
            | "server/discover"
            | "tools/list"
            | "resources/list"
            | "resources/templates/list"
    ) {
        return Ok(None);
    }
    let owner = pair.current_owner(store, current_time()?, None)?;
    let modern = is_modern(request);
    let response = match method {
        "notifications/initialized"
            if !modern && request.get("id").map_or(true, Value::is_null) =>
        {
            NativeReadReply {
                status: 202,
                body: Value::Null,
            }
        }
        "notifications/initialized" | "ping" | "initialize" if modern => {
            method_error(request, 404, -32601, "Method not found")
        }
        "notifications/initialized" => method_error(request, 200, -32601, "Method not found"),
        "server/discover" if !modern => method_error(
            request,
            200,
            -32600,
            "server/discover requires modern MCP metadata",
        ),
        "ping" => result(request, json!({}), false, method),
        "initialize" => {
            // The implemented native resource read calls are private and
            // stored-personal only; no subscription transport exists.
            let mut capabilities = json!({"tools":{"listChanged":false}});
            if !pair.is_configured() {
                capabilities["resources"] = json!({"subscribe":false,"listChanged":false});
            }
            result(
                request,
                json!({"protocolVersion":"2024-11-05","serverInfo":server_info(),
                "instructions":INSTRUCTIONS,"capabilities":capabilities}),
                false,
                method,
            )
        }
        "server/discover" => {
            let read = paired_read_capability(store, pair)?;
            let mut capabilities = json!({});
            if read {
                capabilities["tools"] = json!({});
                if !pair.is_configured() {
                    capabilities["resources"] = json!({});
                }
            }
            result(
                request,
                json!({"supportedVersions":[MODERN],"capabilities":capabilities,
                "instructions":INSTRUCTIONS}),
                true,
                method,
            )
        }
        "tools/list" => {
            let read = paired_read_capability(store, pair)?;
            result(request, tool_manifest(pair, read)?, modern, method)
        }
        "resources/list" => {
            let read = paired_read_capability(store, pair)?;
            let resources = if read && !pair.is_configured() {
                json!([{"uri":"userio://conversations","name":"Recent conversations","mimeType":"application/json"},
                    {"uri":"userio://inbox/unread","name":"Unread inbox","mimeType":"application/json"}])
            } else {
                json!([])
            };
            result(request, json!({"resources":resources}), modern, method)
        }
        "resources/templates/list" => {
            result(request, json!({"resourceTemplates":[]}), modern, method)
        }
        _ => return Ok(None),
    };
    if pair.current_owner(store, current_time()?, None)? != owner {
        return Err(unavailable());
    }
    Ok(Some(response))
}
