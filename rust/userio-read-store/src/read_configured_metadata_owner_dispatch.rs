//! Generic exact owner metadata effects, shared by configured completion
//! and the separately verified direct stored/web access paths.
use super::super::{
    configured_search_admission, NativeReadReply, NativeReadRuntimeHandle, OwnerGetReply,
    VerifiedRawReadFact,
};
use super::{
    claim_log_rest_reply, forbidden, secretary_overview_reply, unavailable,
    ConfiguredMetadataResult, ConfiguredMetadataTarget, ObservedMetadataCapabilities,
};
use crate::{
    owner_read_router::decoded_conversation_id,
    private_read_target::ParsedReadTarget,
    verified_read_admission::{VerifiedCapabilityMask, VerifiedOwnerTarget, VerifiedReadDecision},
    AdmittedOwner,
};
use serde_json::json;

impl NativeReadRuntimeHandle {
    pub(super) fn finish_generic_owner_metadata(
        &self,
        owner: &AdmittedOwner<'_>,
        capabilities: &ObservedMetadataCapabilities,
        raw_target: &str,
        parsed: &ParsedReadTarget<'_>,
        selected_target: ConfiguredMetadataTarget,
        wire_context: bool,
    ) -> Result<ConfiguredMetadataResult, NativeReadReply> {
        if matches!(
            selected_target,
            ConfiguredMetadataTarget::SearchSettings | ConfiguredMetadataTarget::SearchIndex
        ) {
            if !capabilities.read {
                return Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":"read_capability_disabled"}),
                }
                .into());
            }
            let body = configured_search_admission::direct_search_public_metadata(
                self.service.store(),
                owner,
                selected_target == ConfiguredMetadataTarget::SearchIndex,
            )?;
            return Ok(NativeReadReply { status: 200, body }.into());
        }
        if selected_target == ConfiguredMetadataTarget::ConversationSearch {
            if !capabilities.read {
                return Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":"read_capability_disabled"}),
                }
                .into());
            }
            let query = parsed.query_pairs();
            if query
                .iter()
                .find(|(k, v)| *k == "scope" && !v.is_empty())
                .map(|(_, v)| *v)
                == Some("message")
            {
                let body = configured_search_admission::direct_exact_http_message_search(
                    self.service.store(),
                    &self.search_text_coverage_cache,
                    owner,
                    VerifiedCapabilityMask {
                        read: capabilities.read,
                        send: capabilities.send,
                        download: capabilities.download,
                    },
                    &query,
                )?;
                return Ok(NativeReadReply { status: 200, body }.into());
            }
            let opts = match crate::conversation_search_exact::parse_options(&query) {
                Ok(opts) => opts,
                Err(error) => {
                    let (status, error) = error.reply();
                    return Ok(NativeReadReply {
                        status,
                        body: json!({"error":error}),
                    }
                    .into());
                }
            };
            let store = self.service.store();
            let snapshot = store
                .connection
                .unchecked_transaction()
                .map_err(|_| unavailable())?;
            let current =
                crate::owner_read_router::observed_direct_capabilities(&snapshot, owner.user_id())
                    .map_err(|_| unavailable())?;
            if !current.read() || current.download() != capabilities.download {
                return Err(unavailable());
            }
            let body = match crate::conversation_search_exact::search_in_snapshot(
                &snapshot,
                owner,
                &opts,
                capabilities.download,
            ) {
                Ok(body) => body,
                Err(error) => {
                    let (status, error) = error.reply();
                    return Ok(NativeReadReply {
                        status,
                        body: json!({"error":error}),
                    }
                    .into());
                }
            };
            snapshot.commit().map_err(|_| unavailable())?;
            return Ok(NativeReadReply { status: 200, body }.into());
        }
        if selected_target == ConfiguredMetadataTarget::ConversationSecretary {
            let store = self.service.store();
            let snapshot = store
                .connection
                .unchecked_transaction()
                .map_err(|_| unavailable())?;
            let role: String = snapshot
                .query_row(
                    "SELECT role FROM main.users WHERE id=?1 COLLATE BINARY",
                    [owner.user_id()],
                    |r| r.get(0),
                )
                .map_err(|_| unavailable())?;
            // Legacy checks owner role before read or conversation lookup.
            if role != "owner" {
                return Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":"owner required"}),
                }
                .into());
            }
            if !capabilities.read {
                return Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":"read_capability_disabled"}),
                }
                .into());
            }
            if !crate::owner_read_router::observed_direct_capabilities(&snapshot, owner.user_id())
                .map_err(|_| unavailable())?
                .read()
            {
                return Err(unavailable());
            }
            let id = decoded_conversation_id(parsed.path, "/secretary").ok_or_else(unavailable)?;
            let reply = secretary_overview_reply(owner, &id, &snapshot)?;
            snapshot.commit().map_err(|_| unavailable())?;
            return Ok(reply.into());
        }
        if selected_target == ConfiguredMetadataTarget::SourceUploadStatus {
            return Ok(source_upload_status_http::serve_source_upload_status(
                self.service.store(),owner,capabilities.send,parsed
            ).into());
        }
        if selected_target == ConfiguredMetadataTarget::DiagnosticChat {
            if !capabilities.read {
                return Ok(NativeReadReply { status: 403, body: json!({"error":"read_capability_disabled"}) }.into());
            }
            // parse_qs's default drops blank values; the first nonblank
            // conversation_id is exact and the caller cannot select its owner.
            let query = parsed.query_pairs();
            let id = query.iter().find(|(k,v)| *k=="conversation_id" && !v.is_empty())
                .map(|(_,v)|*v).unwrap_or("");
            let store = self.service.store();
            let snapshot = store.connection.unchecked_transaction().map_err(|_|unavailable())?;
            let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                .map_err(|_|unavailable())?.as_secs_f64();
            let result=crate::ordinary_stored_history::enrichment::completion::diagnostic_chat_read::diagnostic_read_in_snapshot(
                store,&snapshot,owner,id,now).map_err(|_|unavailable())?;
            snapshot.commit().map_err(|_|unavailable())?;
            return Ok(match result {
                Some(body)=>NativeReadReply {status:200,body},
                None=>NativeReadReply {status:404,body:json!({"error":"'diagnostic_chat_not_found'"})},
            }.into());
        }
        if selected_target == ConfiguredMetadataTarget::ProfileShares {
            // Legacy full-personal metadata display is not a content-read
            // grant and does not depend on the personal read preference.
            // Configured services are refused before this common dispatcher.
            let store = self.service.store();
            let snapshot = store
                .connection
                .unchecked_transaction()
                .map_err(|_| unavailable())?;
            let body = store
                .owner_incoming_profile_shares_in_snapshot(owner, &snapshot)
                .map_err(|_| unavailable())?;
            snapshot.commit().map_err(|_| unavailable())?;
            return Ok(NativeReadReply { status: 200, body }.into());
        }
        if selected_target == ConfiguredMetadataTarget::PersonalTokens {
            // Existing personal settings read is independent of content-read preference.
            // No account/grant selection may come from the query.
            let store = self.service.store();
            if !store.connection.is_readonly("main").map_err(|_| unavailable())? {
                return Err(unavailable());
            }
            let snapshot = store.connection.unchecked_transaction().map_err(|_| unavailable())?;
            let body = crate::owner_personal_token_list::personal_token_list_in_snapshot(
                &snapshot, owner,
            ).map_err(|_| unavailable())?;
            snapshot.commit().map_err(|_| unavailable())?;
            return Ok(NativeReadReply { status: 200, body }.into());
        }
        if selected_target == ConfiguredMetadataTarget::AutoReplyRules {
            // Direct stored/web principal already admitted by the actual
            // staged REST verifier. Legacy does not add a resource read gate
            // for this personal settings list.
            let store = self.service.store();
            let snapshot = store
                .connection
                .unchecked_transaction()
                .map_err(|_| unavailable())?;
            let body = crate::auto_reply_schema::auto_reply_rules_in_snapshot(&snapshot, owner)
                .map_err(|_| unavailable())?;
            snapshot.commit().map_err(|_| unavailable())?;
            return Ok(NativeReadReply { status: 200, body }.into());
        }
        if selected_target == ConfiguredMetadataTarget::SourceCursor {
            // The staged direct verifier already applied the actual legacy
            // stored/web credential scope for this raw target. The configured
            // service has its separate receipt path; source cursor metadata
            // has no extra resource-read capability check.
            use crate::cursor_reads::ConfiguredCursorReadError;
            let response = match self.service.store().direct_source_cursor_metadata(owner, raw_target) {
                Ok(body) => NativeReadReply { status: 200, body },
                Err(ConfiguredCursorReadError::SourceRequired) => NativeReadReply {
                    status: 400,
                    body: json!({"error":"source is required"}),
                },
                Err(ConfiguredCursorReadError::Unavailable) => unavailable(),
            };
            return Ok(response.into());
        }
        if selected_target == ConfiguredMetadataTarget::Inbox {
            if !capabilities.read {
                return Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":"read_capability_disabled"}),
                }
                .into());
            }
            let store = self.service.store();
            let snapshot = store
                .connection
                .unchecked_transaction()
                .map_err(|_| unavailable())?;
            if !crate::owner_read_router::observed_direct_capabilities(&snapshot, owner.user_id())
                .map_err(|_| unavailable())?
                .read()
            {
                return Err(unavailable());
            }
            let query = parsed.query_pairs();
            // The one existing ordinary HTTP engine, not MCP inbox reply
            // associations or its normalized source/limit. Preserve the
            // first case-sensitive parsed channel and fixed legacy page.
            use crate::{
                read_contract::legacy_http_inbox_channel, workspace_chat_policy::ReadCapabilityFact,
            };
            let body = store
                .owner_configured_http_inbox_in_snapshot(
                    owner,
                    ReadCapabilityFact::Enabled,
                    legacy_http_inbox_channel(&query),
                    &snapshot,
                )
                .map_err(|_| unavailable())?;
            snapshot.commit().map_err(|_| unavailable())?;
            return Ok(NativeReadReply { status: 200, body }.into());
        }
        if selected_target == ConfiguredMetadataTarget::WorkspaceClaimLog {
            // The activated direct REST resolver already observed the real
            // stored bearer/web session pair and exact path restriction. This
            // snapshot retains its owner; no query field can select another.
            if !capabilities.read {
                return Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":"read_capability_disabled"}),
                }
                .into());
            }
            let event_seq = match crate::read_contract::parse_claim_event_path(parsed.path) {
                Ok(seq) => seq,
                Err(err) => {
                    return Ok(NativeReadReply {
                        status: err.status,
                        body: json!({"error":err.error}),
                    }
                    .into())
                }
            };
            let store = self.service.store();
            let snapshot = store
                .connection
                .unchecked_transaction()
                .map_err(|_| unavailable())?;
            if !crate::owner_read_router::observed_direct_capabilities(&snapshot, owner.user_id())
                .map_err(|_| unavailable())?
                .read()
            {
                return Err(unavailable());
            }
            let reply = claim_log_rest_reply(owner, event_seq, &snapshot)?;
            snapshot.commit().map_err(|_| unavailable())?;
            return Ok(reply.into());
        }
        // The resource decision carries the exact immutable decoded selection
        // from the original authenticated raw target. The concrete dispatcher
        // independently decodes that target and compares the same pairs
        // before requiring read capability and querying this owner.
        let query = parsed.query_pairs();
        // Legacy checks read before selecting or decoding a conversation.
        // Bind exactly the same once-decoded ID and ordered query to the
        // retained request; the existing router rechecks both selections.
        let decoded_conversation =
            if selected_target == ConfiguredMetadataTarget::AnalysisPolicy && capabilities.read {
                decoded_conversation_id(parsed.path, "/analysis-policy")
            } else {
                None
            };
        let target = if selected_target == ConfiguredMetadataTarget::AnalysisPolicy {
            VerifiedOwnerTarget::AnalysisPolicy {
                raw_path: parsed.path,
                decoded_conversation: decoded_conversation.as_deref(),
                query: &query,
            }
        } else if selected_target == ConfiguredMetadataTarget::WorkspaceEvents {
            // The existing owner-wide event handler independently compares
            // this immutable raw target and query before its bounded read.
            VerifiedOwnerTarget::WorkspaceEvents {
                raw_target: raw_target,
                query: &query,
            }
        } else {
            selected_target
                .verified_owner_target(&query)
                .ok_or_else(forbidden)?
        };
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            raw_target,
            VerifiedReadDecision::DirectOwner {
                owner,
                capabilities: VerifiedCapabilityMask {
                    read: capabilities.read,
                    send: capabilities.send,
                    download: capabilities.download,
                },
                target,
            },
        );
        if wire_context {
            return self
                .service
                .serve_context_wire("GET", raw_target, fact)
                .map(ConfiguredMetadataResult::ContextWire)
                .map_err(|reply| match reply {
                    OwnerGetReply::Handled { status, body } => NativeReadReply { status, body },
                    OwnerGetReply::Unhandled => unavailable(),
                });
        }
        let reply = self.serve_verified(Some(self.bind_verified_request(fact)));
        Ok(reply.into())
    }
}

#[path = "source_upload_status_http.rs"]
mod source_upload_status_http;
