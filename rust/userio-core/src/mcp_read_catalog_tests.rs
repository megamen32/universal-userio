use super::*;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../tests/fixtures/mcp_read_catalog.json")).unwrap()
}
fn flag(p: &Value, name: &str, default: bool) -> bool {
    p.get(name).and_then(Value::as_bool).unwrap_or(default)
}

#[test]
fn actual_legacy_descriptors_and_principal_filtering() {
    let fixture = fixture();
    let catalog: Vec<Value> = serde_json::from_str(LEGACY_DESCRIPTORS).unwrap();
    assert_eq!(json!(catalog), fixture["descriptors"]);
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}});
    for case in fixture["principal_cases"].as_array().unwrap() {
        let p = &case["principal"];
        let principal = CatalogPrincipalObservation {
            restrictions: PrincipalRestrictions {
                meeting_recorder: flag(p, "meeting", false),
                messenger_accounts_present: flag(p, "messenger", false),
                read_only: flag(p, "read_only", false),
            },
            direct_owner_verified: true,
            service_account: flag(p, "service", false),
            messenger_grants_present: false,
        };
        // Fixture-only observation of hypothetical full support. This is not
        // the actual native runtime tool inventory.
        let receipt = VerifiedCatalogObservation {
            request: &request,
            principal: &principal,
            capability: Some(CatalogCapabilityObservation {
                principal: &principal,
                request: &request,
                read: flag(p, "read", true),
            }),
            support: Some(VerifiedHandlerSupport {
                principal: &principal,
                request: &request,
                descriptors: &catalog,
            }),
        };
        match project_private_read_catalog(&request, Some(&receipt)) {
            CatalogProjection::PrivateSubset(value) => {
                assert!(
                    !principal.service_account
                        && !principal.restrictions.messenger_accounts_present
                );
                let names: Vec<_> = value["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x["name"].clone())
                    .collect();
                assert_eq!(json!(names), case["legacy_names"]);
                let expected: Vec<_> = catalog
                    .iter()
                    .filter(|x| names.contains(&x["name"]))
                    .collect();
                assert_eq!(value, json!({"tools":expected}));
            }
            CatalogProjection::Unsupported => assert!(
                principal.service_account || principal.restrictions.messenger_accounts_present
            ),
            CatalogProjection::Unavailable => panic!("unexpected unavailable"),
        }
    }
}

#[test]
fn only_exact_independently_supported_schema_and_same_receipt_can_project() {
    let catalog: Vec<Value> = serde_json::from_str(LEGACY_DESCRIPTORS).unwrap();
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let restrictions = PrincipalRestrictions {
        meeting_recorder: false,
        messenger_accounts_present: false,
        read_only: true,
    };
    let principal = CatalogPrincipalObservation {
        restrictions,
        direct_owner_verified: true,
        service_account: false,
        messenger_grants_present: false,
    };
    let foreign = CatalogPrincipalObservation {
        restrictions,
        direct_owner_verified: true,
        service_account: false,
        messenger_grants_present: false,
    };
    let subset = vec![catalog.last().unwrap().clone(), catalog[4].clone()];
    let mut observation = VerifiedCatalogObservation {
        request: &request,
        principal: &principal,
        capability: Some(CatalogCapabilityObservation {
            principal: &principal,
            request: &request,
            read: true,
        }),
        support: Some(VerifiedHandlerSupport {
            principal: &principal,
            request: &request,
            descriptors: &subset,
        }),
    };
    let CatalogProjection::PrivateSubset(body) =
        project_private_read_catalog(&request, Some(&observation))
    else {
        panic!("fixture support")
    };
    // Output order is the original catalog order, not the observation order.
    assert_eq!(body, json!({"tools":[catalog[4],catalog.last().unwrap()]}));
    assert!(matches!(
        project_private_read_catalog(&request, None),
        CatalogProjection::Unavailable
    ));
    assert!(matches!(
        project_private_read_catalog(&request.clone(), Some(&observation)),
        CatalogProjection::Unavailable
    ));
    observation.support = None;
    assert!(matches!(
        project_private_read_catalog(&request, Some(&observation)),
        CatalogProjection::Unavailable
    ));
    observation.support = Some(VerifiedHandlerSupport {
        principal: &foreign,
        request: &request,
        descriptors: &subset,
    });
    assert!(matches!(
        project_private_read_catalog(&request, Some(&observation)),
        CatalogProjection::Unavailable
    ));
    let mut partial = catalog[1].clone(); // search descriptor
    partial["inputSchema"]["properties"]["match_type"]["enum"] = json!(["exact"]);
    let partials = [partial];
    observation.support = Some(VerifiedHandlerSupport {
        principal: &principal,
        request: &request,
        descriptors: &partials,
    });
    assert!(matches!(
        project_private_read_catalog(&request, Some(&observation)),
        CatalogProjection::Unavailable
    ));
    let invented = [json!({"name":"userio.messages.send"})];
    observation.support = Some(VerifiedHandlerSupport {
        principal: &principal,
        request: &request,
        descriptors: &invented,
    });
    assert!(matches!(
        project_private_read_catalog(&request, Some(&observation)),
        CatalogProjection::Unavailable
    ));
    let duplicate = [catalog[0].clone(), catalog[0].clone()];
    observation.support = Some(VerifiedHandlerSupport {
        principal: &principal,
        request: &request,
        descriptors: &duplicate,
    });
    assert!(matches!(
        project_private_read_catalog(&request, Some(&observation)),
        CatalogProjection::Unavailable
    ));
    observation.support = Some(VerifiedHandlerSupport {
        principal: &principal,
        request: &request,
        descriptors: &[],
    });
    let CatalogProjection::PrivateSubset(body) =
        project_private_read_catalog(&request, Some(&observation))
    else {
        panic!("verified empty support")
    };
    assert_eq!(body, json!({"tools":[]}));
    observation.capability = None;
    assert!(matches!(
        project_private_read_catalog(&request, Some(&observation)),
        CatalogProjection::Unavailable
    ));
}

#[test]
fn raw_role_and_wrong_operation_cannot_create_catalog_receipt() {
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"tools/list","owner":"fixture-owner"}});
    let principal = CatalogPrincipalObservation {
        restrictions: PrincipalRestrictions {
            meeting_recorder: false,
            messenger_accounts_present: false,
            read_only: false,
        },
        direct_owner_verified: false,
        service_account: false,
        messenger_grants_present: false,
    };
    let receipt = VerifiedCatalogObservation {
        request: &request,
        principal: &principal,
        capability: None,
        support: None,
    };
    assert!(matches!(
        project_private_read_catalog(&request, Some(&receipt)),
        CatalogProjection::Unsupported
    ));
}
