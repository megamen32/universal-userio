//! Candidate pure control envelope for universal-userio's existing legacy
//! MCP transport. The separate stdio facade retains its own protocol.
//! No origin validation, listener, principal construction, provider, or
//! resource/subscription effect. An absent real trust/support proof refuses.
use super::{
    project_private_read_catalog, CatalogCapabilityObservation, CatalogPrincipalObservation,
    CatalogProjection, VerifiedCatalogObservation,
};
use serde_json::{json, Value};

const LEGACY: &str = "2024-11-05";
const LEGACY_REVISIONS: &[&str] = &[LEGACY, "2025-03-26", "2025-06-18"];
const MODERN: &str = "2026-07-28";
const PROTOCOL_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const INSTRUCTIONS: &str = concat!(
    "UserIO reads user-owned conversations and exposes bounded message media to MCP tools. ",
    "In lists of rows, fields without a value are left out, and a field with the same value in every row ",
    "stands once beside the list, under <list name>_common, instead of in each row."
);

fn server_info() -> Value {
    json!({"name":"universal-userio","version":"0.2.0"})
}
fn server_meta() -> Value {
    json!({"io.modelcontextprotocol/serverInfo":server_info()})
}

/// Observed complete handler family support, from the future same-request
/// trusted composition. The private read catalog alone is NOT complete tool
/// family or resource capability support. Only fictional tests construct any
/// positive support observations at present.
struct VerifiedControlSupport<'a> {
    principal: &'a CatalogPrincipalObservation,
    request: &'a Value,
    tools_complete: bool,
    resources_complete: bool,
    subscription_complete: bool,
}

/// Bind control-plane validation to the already verified direct owner and
/// original immutable request. No public/default/anonymous admission here.
struct VerifiedControlObservation<'a> {
    principal: &'a CatalogPrincipalObservation,
    request: &'a Value,
    capability: Option<CatalogCapabilityObservation<'a>>,
    subscribe: Option<bool>,
    support: Option<VerifiedControlSupport<'a>>,
    catalog: Option<&'a VerifiedCatalogObservation<'a>>,
}

#[derive(Debug, PartialEq)]
enum ControlProjection {
    Silent,
    Response(Value),
    // A verified, private descriptor subset: never a complete advertised
    // tools/list response or public handler registry.
    PrivateCatalog(Value),
    NotControl,
    Unavailable,
}

fn error(id: &Value, code: i64, message: &str, data: Option<Value>) -> ControlProjection {
    let mut body = json!({"code":code,"message":message});
    if let Some(data) = data {
        body["data"] = data;
    }
    ControlProjection::Response(json!({"jsonrpc":"2.0","id":id,"error":body}))
}

fn result(id: &Value, value: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":value})
}

impl VerifiedControlObservation<'_> {
    fn read(&self) -> Option<bool> {
        let capability = self.capability.as_ref()?;
        (std::ptr::eq(capability.request, self.request)
            && std::ptr::eq(capability.principal, self.principal))
        .then_some(capability.read)
    }

    fn complete_family_support(&self, subscribe: bool) -> bool {
        self.support.as_ref().is_some_and(|support| {
            std::ptr::eq(support.request, self.request)
                && std::ptr::eq(support.principal, self.principal)
                && support.tools_complete
                && support.resources_complete
                && (!subscribe || support.subscription_complete)
        })
    }
}

/// Existing legacy and modern control rules, after verified origin and
/// principal admission. Keep not-control methods outside this component.
fn project_control(
    request: &Value,
    verified: Option<&VerifiedControlObservation<'_>>,
) -> ControlProjection {
    use ControlProjection::*;
    let Some(verified) = verified else {
        return Unavailable;
    };
    let principal = verified.principal;
    if !std::ptr::eq(verified.request, request)
        || !principal.direct_owner_verified
        || principal.service_account
        || principal.messenger_grants_present
        || principal.restrictions.messenger_accounts_present
        || principal.restrictions.meeting_recorder
    {
        return Unavailable;
    }
    if !request.is_object() || request["jsonrpc"].as_str() != Some("2.0") {
        return error(&Value::Null, -32600, "Invalid Request", None);
    }
    let id = &request["id"];
    if id.is_null() {
        return Silent;
    }
    let empty = json!({});
    let params = request.get("params").unwrap_or(&empty);
    if !params.is_object() {
        return error(id, -32602, "Invalid params", None);
    }
    let meta = params.get("_meta").and_then(Value::as_object);
    let version = meta.and_then(|m| m.get(PROTOCOL_KEY));
    let modern = version.and_then(Value::as_str) == Some(MODERN);
    if let Some(version) = version {
        if !modern
            && !version
                .as_str()
                .is_some_and(|v| LEGACY_REVISIONS.contains(&v))
        {
            return error(
                id,
                -32022,
                "Unsupported protocol version",
                Some(json!({"supported":[MODERN],"requested":version})),
            );
        }
    }
    if modern
        && !meta
            .and_then(|m| m.get(CLIENT_KEY))
            .is_some_and(Value::is_object)
    {
        return error(
            id,
            -32600,
            "Modern MCP request requires clientCapabilities metadata",
            None,
        );
    }
    match request["method"].as_str() {
        Some("initialize") if modern => error(id, -32601, "Method not found", None),
        Some("initialize") => {
            let Some(read) = verified.read() else {
                return Unavailable;
            };
            let Some(subscribe) = verified.subscribe else {
                return Unavailable;
            };
            let subscribe = read && subscribe;
            // Do not claim legacy tools/resources (or subscribe) support
            // until the actual complete handler families are observed.
            if !verified.complete_family_support(subscribe) {
                return Unavailable;
            }
            Response(result(
                id,
                json!({
                    "protocolVersion":LEGACY,"serverInfo":server_info(),"instructions":INSTRUCTIONS,
                    "capabilities":{"tools":{"listChanged":false},
                        "resources":{"subscribe":subscribe,"listChanged":false}}
                }),
            ))
        }
        Some("server/discover") if !modern => error(
            id,
            -32600,
            "server/discover requires modern MCP metadata",
            None,
        ),
        Some("server/discover") => {
            let Some(read) = verified.read() else {
                return Unavailable;
            };
            if read && !verified.complete_family_support(false) {
                return Unavailable;
            }
            let capabilities = if read {
                json!({"tools":{},"resources":{}})
            } else {
                json!({})
            };
            Response(result(
                id,
                json!({
                    "resultType":"complete","supportedVersions":[MODERN],"capabilities":capabilities,
                    "_meta":server_meta(),"instructions":INSTRUCTIONS,"ttlMs":300000,"cacheScope":"private"
                }),
            ))
        }
        Some("ping") if !modern => Response(result(id, json!({}))),
        Some("ping" | "notifications/initialized") => error(id, -32601, "Method not found", None),
        Some("tools/list") => {
            let Some(catalog) = verified.catalog else {
                return Unavailable;
            };
            if !std::ptr::eq(catalog.principal, principal) {
                return Unavailable;
            }
            let CatalogProjection::PrivateSubset(payload) =
                project_private_read_catalog(request, Some(catalog))
            else {
                return Unavailable;
            };
            // Partial descriptors deliberately have no JSON-RPC envelope,
            // resultType, TTL or cache scope. Those require a complete
            // independently observed catalog and runtime handler registry.
            PrivateCatalog(payload)
        }
        _ => NotControl,
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::PrincipalRestrictions;
    use super::super::{VerifiedHandlerSupport, LEGACY_DESCRIPTORS};
    use super::*;

    fn principal() -> CatalogPrincipalObservation {
        CatalogPrincipalObservation {
            restrictions: PrincipalRestrictions {
                meeting_recorder: false,
                messenger_accounts_present: false,
                read_only: false,
            },
            direct_owner_verified: true,
            service_account: false,
            messenger_grants_present: false,
        }
    }

    #[test]
    fn exact_existing_legacy_control_vectors_with_fictional_complete_support() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../tests/fixtures/mcp_control.json")).unwrap();
        let descriptors: Vec<Value> = serde_json::from_str(LEGACY_DESCRIPTORS).unwrap();
        let principal = principal();
        for case in cases {
            let request = &case["request"];
            let read = case["read"].as_bool().unwrap();
            let capability = || CatalogCapabilityObservation {
                principal: &principal,
                request,
                read,
            };
            let catalog = VerifiedCatalogObservation {
                request,
                principal: &principal,
                capability: Some(capability()),
                support: Some(VerifiedHandlerSupport {
                    principal: &principal,
                    request,
                    descriptors: &descriptors[..2],
                }),
            };
            let receipt = VerifiedControlObservation {
                request,
                principal: &principal,
                capability: Some(capability()),
                subscribe: case["subscribe"].as_bool(),
                support: Some(VerifiedControlSupport {
                    request,
                    principal: &principal,
                    tools_complete: true,
                    resources_complete: true,
                    subscription_complete: true,
                }),
                catalog: Some(&catalog),
            };
            let observed = project_control(request, Some(&receipt));
            let expected = match case["kind"].as_str().unwrap() {
                "silent" => ControlProjection::Silent,
                "private_catalog" => ControlProjection::PrivateCatalog(
                    json!({"tools":case["expected"]["result"]["tools"]}),
                ),
                _ => ControlProjection::Response(case["expected"].clone()),
            };
            assert_eq!(observed, expected, "{request}");
        }
    }

    #[test]
    fn missing_admission_support_or_mismatched_request_never_advertises() {
        let principal = principal();
        let request = json!({"jsonrpc":"2.0","id":1,"method":"initialize"});
        let receipt = VerifiedControlObservation {
            principal: &principal,
            request: &request,
            capability: Some(CatalogCapabilityObservation {
                principal: &principal,
                request: &request,
                read: true,
            }),
            subscribe: Some(true),
            support: None,
            catalog: None,
        };
        assert_eq!(
            project_control(&request, None),
            ControlProjection::Unavailable
        );
        assert_eq!(
            project_control(&request, Some(&receipt)),
            ControlProjection::Unavailable
        );
        assert_eq!(
            project_control(&request.clone(), Some(&receipt)),
            ControlProjection::Unavailable
        );
        let mut receipt = receipt;
        receipt.support = Some(VerifiedControlSupport {
            principal: &principal,
            request: &request,
            tools_complete: true,
            resources_complete: true,
            subscription_complete: false,
        });
        assert_eq!(
            project_control(&request, Some(&receipt)),
            ControlProjection::Unavailable
        );
    }
}
