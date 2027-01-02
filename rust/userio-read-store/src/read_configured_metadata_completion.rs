//! Complete the already-verified configured metadata request, rechecking
//! the original same-runtime, same-owner bound authority before dispatch.
use super::super::{NativeReadReply, NativeReadRuntimeHandle};
use super::{
    claim_log_rest_reply, configured_receipt, current_capabilities, forbidden, unavailable,
    BoundConfiguredMetadata, ConfiguredMetadataResult, ConfiguredMetadataTarget,
    ConfiguredSourceCursorReceipt, ConfiguredWebhookMetadataReceipt,
};
use crate::{private_read_target::decode_path, AdmittedOwner};
use serde_json::json;

impl NativeReadRuntimeHandle {
    pub(super) fn finish_private_configured_metadata(
        &self,
        bound: BoundConfiguredMetadata<'_, '_>,
        wire_context: bool,
    ) -> Result<ConfiguredMetadataResult, NativeReadReply> {
        if wire_context && bound.target != ConfiguredMetadataTarget::Context {
            return Err(forbidden());
        }
        if !std::ptr::eq(self, bound.runtime)
            || !bound.target.matches_raw(bound.raw_target, &bound.parsed)
        {
            return Err(forbidden());
        }
        if !bound.inbound.proves_no_inbound_match_for(bound.policy) {
            return Err(unavailable());
        }
        let store = self.service.store();
        let outer = configured_receipt(&bound.outer)?;
        let inner = configured_receipt(&bound.inner)?;
        let capabilities = current_capabilities(store, inner)?;
        if capabilities != bound.capabilities {
            return Err(unavailable());
        }
        let outer_facts = outer.current_identity(store).map_err(|_| unavailable())?;
        let inner_facts = inner.current_identity(store).map_err(|_| unavailable())?;
        if outer_facts != inner_facts || inner_facts.role() != "owner" {
            return Err(unavailable());
        }

        // Legacy _principal() returns store.owner() for the configured
        // bearer, and store.owner() constructs service_account=True.
        // Self-display reports this exact verified identity but cannot
        // manage connections, irrespective of the observed read setting.
        // It never constructs an admitted resource-owner capability.
        if bound.target == ConfiguredMetadataTarget::SourceUploadStatus {
            return Ok(NativeReadReply {status:403,body:json!({"error":"send_capability_disabled"})}.into());
        }
        if bound.target == ConfiguredMetadataTarget::ProfileShares {
            return Ok(NativeReadReply {
                status: 403,
                body: json!({"ok":false,"error":"full_profile_required"}),
            }
            .into());
        }
        if bound.target == ConfiguredMetadataTarget::PersonalTokens {
            // Existing GET requires a personal login, never a service account.
            return Ok(NativeReadReply {
                status: 403,
                body: json!({"error":"personal login required"}),
            }
            .into());
        }
        if bound.target == ConfiguredMetadataTarget::AutoReplyRules {
            // Existing personal-login-only settings surface; a configured
            // service identity receives the legacy refusal even if read is on.
            return Ok(NativeReadReply {
                status: 403,
                body: json!({"error":"personal_login_required"}),
            }
            .into());
        }
        if bound.target == ConfiguredMetadataTarget::ConnectionPrincipal {
            return Ok(NativeReadReply {
                status: 200,
                body: json!({
                    "user_id": inner_facts.user_id(),
                    "username": inner_facts.username(),
                    "can_manage": false,
                }),
            }
            .into());
        }

        // Legacy configured owner may read only their own incoming webhook
        // settings display independently of the resource read capability.
        // Consume an exact self-metadata receipt, not AdmittedOwner or a
        // manufactured ReadCapabilityFact. The existing read-gated webhook
        // helper remains independently protected.
        if bound.target == ConfiguredMetadataTarget::IncomingWebhookStatus {
            let body = store
                .configured_incoming_webhook_status(ConfiguredWebhookMetadataReceipt {
                    store,
                    outer,
                    inner,
                })
                .map_err(|_| unavailable())?;
            return Ok(NativeReadReply { status: 200, body }.into());
        }

        if bound.target == ConfiguredMetadataTarget::SourceCursor {
            use crate::cursor_reads::ConfiguredCursorReadError;
            let response =
                match store.configured_source_cursor_metadata(ConfiguredSourceCursorReceipt {
                    store,
                    outer,
                    inner,
                    capabilities: &capabilities,
                    raw_target: bound.raw_target,
                }) {
                    Ok(body) => NativeReadReply { status: 200, body },
                    Err(ConfiguredCursorReadError::SourceRequired) => NativeReadReply {
                        status: 400,
                        body: json!({"error":"source is required"}),
                    },
                    Err(ConfiguredCursorReadError::Unavailable) => unavailable(),
                };
            return Ok(response.into());
        }

        // Positive same-store configured verification, observed capability
        // facts, and exact preference target are required before creating
        // the existing crate-private admitted owner. No self-display or
        // other route can reuse that target or substitute owner/mask.
        let owner = AdmittedOwner::from_admission(inner_facts.user_id()).ok_or_else(unavailable)?;
        // Unlike a general direct owner, the verified configured service
        // bearer is precisely the legacy service-account principal. Consume
        // only its retained immutable detail target here; the generic owner
        // router has no service-account fact and cannot mint this authority.
        if bound.target == ConfiguredMetadataTarget::SecretaryJob {
            use crate::secretary_store_read::SecretaryReadError;
            if !capabilities.read {
                return Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":"read_capability_disabled"}),
                }
                .into());
            }
            // Legacy parse_qs ignores blank entries. Nonblank query values
            // are refused before selecting the once-unquoted job ID.
            if bound
                .parsed
                .decoded_query
                .iter()
                .any(|(_, value)| !value.is_empty())
            {
                return Ok(NativeReadReply {
                    status: 400,
                    body: json!({"error":"invalid secretary job query"}),
                }
                .into());
            }
            let raw_id = bound
                .parsed
                .path
                .strip_prefix(bound.target.raw_target())
                .ok_or_else(forbidden)?;
            let job_id = decode_path(raw_id);
            let reply = match store.secretary_job(&owner, &job_id) {
                Ok(job) => NativeReadReply {
                    status: 200,
                    body: json!({"job":job}),
                },
                Err(SecretaryReadError::InvalidJobId) => NativeReadReply {
                    status: 400,
                    body: json!({"error":"invalid secretary job id"}),
                },
                Err(SecretaryReadError::NotFound) => NativeReadReply {
                    status: 404,
                    body: json!({"error":"secretary job not found"}),
                },
                Err(_) => unavailable(),
            };
            return Ok(reply.into());
        }
        // The existing service-only list shares the configured receipt (not
        // direct-user or delegated authority). Retain legacy parse_qs blank
        // handling, singleton recognized fields, and validation ordering.
        if bound.target == ConfiguredMetadataTarget::SecretaryJobs {
            use crate::{
                read_contract::parse_bounded_python_integer,
                secretary_store_read::SecretaryReadError,
            };
            if !capabilities.read {
                return Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":"read_capability_disabled"}),
                }
                .into());
            }
            let (mut status, mut limit) = (None, None);
            let invalid_query = || NativeReadReply {
                status: 400,
                body: json!({"error":"invalid secretary job query"}),
            };
            let pairs = bound.parsed.query_pairs();
            for (key, value) in pairs {
                if value.is_empty() {
                    continue;
                }
                let slot = match key {
                    "status" => &mut status,
                    "limit" => &mut limit,
                    _ => return Ok(invalid_query().into()),
                };
                if slot.replace(value).is_some() {
                    return Ok(invalid_query().into());
                }
            }
            // Legacy converts int() before calling the store, where status
            // is validated before its bounded limit. Saturation preserves
            // that ordering without allocating an arbitrary big integer.
            let limit = match parse_bounded_python_integer(limit.unwrap_or("20")) {
                Ok(value) => value,
                Err(error) => {
                    return Ok(NativeReadReply {
                        status: error.status,
                        body: json!({"error":error.error}),
                    }
                    .into())
                }
            };
            return Ok(
                match store.secretary_jobs(&owner, status.unwrap_or("accepted"), limit) {
                    Ok(jobs) => NativeReadReply {
                        status: 200,
                        body: json!({"jobs":jobs}),
                    },
                    Err(SecretaryReadError::InvalidStatus) => NativeReadReply {
                        status: 400,
                        body: json!({"error":"unsupported secretary job status"}),
                    },
                    Err(SecretaryReadError::InvalidLimit) => NativeReadReply {
                        status: 400,
                        body: json!({"error":"secretary job limit must be between 1 and 100"}),
                    },
                    Err(_) => unavailable(),
                }
                .into(),
            );
        }
        if matches!(
            bound.target,
            ConfiguredMetadataTarget::WorkspaceClaimLog
                | ConfiguredMetadataTarget::WorkspacePreflight
                | ConfiguredMetadataTarget::Inbox
        ) {
            use crate::{
                read_contract::{
                    legacy_http_inbox_channel, parse_claim_event_path, parse_preflight_event_path,
                },
                workspace_chat_policy::ReadCapabilityFact,
            };
            // Legacy rejects disabled read before parsing the event. Query
            // pairs do not select an owner; the verified configured owner
            // remains bound to the exact raw target and this opened store.
            if !capabilities.read {
                return Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":if bound.target == ConfiguredMetadataTarget::WorkspacePreflight {
                        "service account with read capability required"
                    } else { "read_capability_disabled" }}),
                }
                .into());
            }
            // The claim handler's error ordering stays unchanged. Inbox
            // has no integer selector and only its exact parsed channel.
            let event_seq = if bound.target != ConfiguredMetadataTarget::Inbox {
                let selection = if bound.target == ConfiguredMetadataTarget::WorkspacePreflight {
                    parse_preflight_event_path(bound.parsed.path)
                } else {
                    parse_claim_event_path(bound.parsed.path)
                };
                match selection {
                    Ok(value) => Some(value),
                    Err(err) => {
                        return Ok(NativeReadReply {
                            status: err.status,
                            body: json!({"error":err.error}),
                        }
                        .into())
                    }
                }
            } else {
                None
            };
            let snapshot = store
                .connection
                .unchecked_transaction()
                .map_err(|_| unavailable())?;
            // Retain the same verified owner and permissions inside the
            // actual transaction that supplies the claim and log.
            let snapshot_caps = store
                .configured_capabilities_in_snapshot(inner, &snapshot)
                .map_err(|_| unavailable())?;
            if !snapshot_caps.read()
                || snapshot_caps.subscribe() != capabilities.subscribe
                || snapshot_caps.send() != capabilities.send
                || snapshot_caps.download() != capabilities.download
                || outer.current_identity(store).map_err(|_| unavailable())? != inner_facts
                || inner.current_identity(store).map_err(|_| unavailable())? != inner_facts
            {
                return Err(unavailable());
            }
            let Some(event_seq) = event_seq else {
                let query = bound.parsed.query_pairs();
                let body = store
                    .owner_configured_http_inbox_in_snapshot(
                        &owner,
                        ReadCapabilityFact::Enabled,
                        legacy_http_inbox_channel(&query),
                        &snapshot,
                    )
                    .map_err(|_| unavailable())?;
                snapshot.commit().map_err(|_| unavailable())?;
                return Ok(NativeReadReply { status: 200, body }.into());
            };
            if bound.target == ConfiguredMetadataTarget::WorkspacePreflight {
                let body = store
                    .configured_automatic_preflight_in_snapshot(
                        &owner,
                        event_seq,
                        ReadCapabilityFact::Enabled,
                        &snapshot,
                    )
                    .map_err(|_| unavailable())?;
                snapshot.commit().map_err(|_| unavailable())?;
                return Ok(NativeReadReply { status: 200, body }.into());
            }
            let reply = claim_log_rest_reply(&owner, event_seq, &snapshot)?;
            snapshot.commit().map_err(|_| unavailable())?;
            return Ok(reply.into());
        }
        self.finish_generic_owner_metadata(
            &owner,
            &capabilities,
            bound.raw_target,
            &bound.parsed,
            bound.target,
            wire_context,
        )
    }
}
