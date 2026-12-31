//! Dispatch of a received raw request, retaining the original transport custody.
use super::*;

impl NativeConfiguredMetadataTransport {
    pub fn serve_dispatch_received(
        &self,
        request: NativeConfiguredDispatchRequest<'_, '_>,
    ) -> Option<NativeReadReply> {
        if !std::ptr::eq(self, request.transport) {
            return Some(NativeReadReply {
                status: 403,
                body: json!({"error":"forbidden"}),
            });
        }
        if self.passive_only() && !matches!(&request.request, RawDispatch::PassiveTelegram(_) | RawDispatch::Metadata(_)) {
            return Some(NativeReadReply{status:403,body:json!({"error":"forbidden"})});
        }
        match request.request {
            RawDispatch::PassiveTelegram(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:403,body:json!({"error":"forbidden"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged {primary,policy} => match primary.try_borrow_mut() {
                    Ok(mut stage) => serve_passive_telegram_pending(&mut stage,policy,pending),
                    Err(_) => NativeReadReply{status:503,body:json!({"error":"inbound service unavailable"})},
                },
            }),
            RawDispatch::Metadata(head) => self.serve_received(NativeConfiguredRequest {
                transport: request.transport,
                head,
            }),
            RawDispatch::WebSessionLogin(_) => Some(NativeReadReply{status:503,body:json!({"error":"web session response required"})}),
            RawDispatch::PasswordLogin(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply {status:503,body:json!({"error":"login service unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged {primary,..} => match primary.try_borrow_mut() {
                    Ok(mut stage) => stage.with_primary(|store,writer|password_login::serve_password_login(pending,store,writer))
                        .unwrap_or_else(|_|NativeReadReply {status:503,body:json!({"error":"login service unavailable"})}),
                    Err(_)=>NativeReadReply {status:503,body:json!({"error":"login service unavailable"})},
                },
            }),
            RawDispatch::LocalRead(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"conversation read writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|{
                        let target=pending.head().raw_target().to_owned();
                        let owned:Vec<_>=pending.head().header_pairs().map(|(key,value)|(key.to_owned(),value.to_owned())).collect();
                        let headers:Vec<_>=owned.iter().map(|(key,value)|(key.as_str(),value.as_str())).collect();
                        crate::primary_write_transaction::serve_direct_http_read_through(store,writer,policy,&target,&headers,
                            ||pending.read_body().map(|message|message.body().to_vec()).map_err(receive_refusal),
                            ||std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_secs_f64()).unwrap_or(f64::NAN))
                    }).unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"conversation read writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"conversation read writer unavailable"})},
                },
            }),
            RawDispatch::PersonalSend(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"draft writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|{
                        let target=pending.head().raw_target().to_owned();
                        let owned:Vec<_>=pending.head().header_pairs().map(|(key,value)|(key.to_owned(),value.to_owned())).collect();
                        let headers:Vec<_>=owned.iter().map(|(key,value)|(key.as_str(),value.as_str())).collect();
                        crate::primary_write_transaction::direct_immediate_send_with_clock(store,writer,policy,&target,&headers,
                            ||pending.read_body().map(|message|message.body().to_vec()).map_err(receive_refusal),
                            ||std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_secs_f64()).unwrap_or(f64::NAN))
                    }).unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"draft writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"draft writer unavailable"})},
                },
            }),
            RawDispatch::LocalConversationCreate(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"conversation writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|{
                        let target=pending.head().raw_target().to_owned();
                        let owned:Vec<_>=pending.head().header_pairs().map(|(key,value)|(key.to_owned(),value.to_owned())).collect();
                        let headers:Vec<_>=owned.iter().map(|(key,value)|(key.as_str(),value.as_str())).collect();
                        crate::primary_write_transaction::serve_direct_http_local_create(store,writer,policy,&target,&headers,
                            ||pending.read_body().map(|message|message.body().to_vec()).map_err(receive_refusal))
                    }).unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"conversation writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"conversation writer unavailable"})},
                },
            }),
            RawDispatch::MessagesPrepare(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"draft writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|{
                        let target=pending.head().raw_target().to_owned();
                        let owned:Vec<_>=pending.head().header_pairs().map(|(key,value)|(key.to_owned(),value.to_owned())).collect();
                        let headers:Vec<_>=owned.iter().map(|(key,value)|(key.as_str(),value.as_str())).collect();
                        crate::primary_write_transaction::serve_direct_http_messages_prepare(store,writer,policy,&target,&headers,
                            ||pending.read_body().map(|message|message.body().to_vec()).map_err(receive_refusal))
                    }).unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"draft writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"draft writer unavailable"})},
                },
            }),
            RawDispatch::DraftPatch(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"draft writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|{
                        let target=pending.head().raw_target().to_owned();
                        let owned:Vec<_>=pending.head().header_pairs().map(|(key,value)|(key.to_owned(),value.to_owned())).collect();
                        let headers:Vec<_>=owned.iter().map(|(key,value)|(key.as_str(),value.as_str())).collect();
                        crate::primary_write_transaction::serve_direct_http_patch_draft(store,writer,policy,&target,&headers,
                            ||pending.read_body().map(|message|message.body().to_vec()).map_err(receive_refusal))
                    }).unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"draft writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"draft writer unavailable"})},
                },
            }),
            RawDispatch::WorkspaceAutomaticTriage(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"workspace triage writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|workspace_automatic_triage::serve_workspace_automatic_triage(pending,store,writer,policy))
                        .unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"workspace triage writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"workspace triage writer unavailable"})},
                },
            }),
            RawDispatch::SecretaryProgress(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"secretary writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|secretary_progress::serve_secretary_progress(pending,store,writer,policy))
                        .unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"secretary writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"secretary writer unavailable"})},
                },
            }),
            RawDispatch::SecretaryTriage(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"secretary writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|secretary_triage::serve_secretary_triage(pending,store,writer,policy))
                        .unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"secretary writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"secretary writer unavailable"})},
                },
            }),
            RawDispatch::SecretaryDeep(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"secretary writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|secretary_deep::serve_secretary_deep(pending,store,writer,policy))
                        .unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"secretary writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"secretary writer unavailable"})},
                },
            }),
            RawDispatch::AnalysisPolicyWrite(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"analysis policy writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|analysis_policy_write::serve_analysis_policy(pending,store,writer,policy))
                        .unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"analysis policy writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"analysis policy writer unavailable"})},
                },
            }),
            RawDispatch::ConversationAccountPin(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"account assignment writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|conversation_account_pin::serve_account_pin(pending,store,writer,policy))
                        .unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"account assignment writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"account assignment writer unavailable"})},
                },
            }),
            RawDispatch::AutoReplyRules(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"auto-reply writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|auto_reply_rules::serve_auto_reply_rules(pending,store,writer,policy))
                        .unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"auto-reply writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"auto-reply writer unavailable"})},
                },
            }),
            RawDispatch::ContextPreferenceWrite(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"context preference writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary_runtime(|runtime,writer|context_preference_write::serve_context_preferences(pending,runtime,writer,policy))
                        .unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"context preference writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"context preference writer unavailable"})},
                },
            }),
            RawDispatch::AiSettingsPublic(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"AI settings writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|ai_settings_public::serve_ai_settings_public(pending,store,writer,policy))
                        .unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"AI settings writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"AI settings writer unavailable"})},
                },
            }),
            RawDispatch::PreferencesWrite(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"capability writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|preferences_write::serve_preferences_write(pending,store,writer,policy))
                        .unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"capability writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"capability writer unavailable"})},
                },
            }),
            RawDispatch::WorkspaceClaim(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"workspace claim writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|workspace_claim::serve_workspace_claim(pending,store,writer,policy))
                        .unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"workspace claim writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"workspace claim writer unavailable"})},
                },
            }),
            RawDispatch::Primary(pending) => Some(match &self.runtime {
                TransportRuntime::Read(runtime) => {
                    let (runtime, policy) = runtime.retained_pair();
                    runtime.serve_private_primary_mcp_pending(policy, pending)
                }
                #[cfg(all(
                    target_os = "linux",
                    target_pointer_width = "64",
                    any(target_env = "gnu", target_env = "musl"),
                    feature = "audited-writer-sqlite"
                ))]
                TransportRuntime::Staged { primary, policy } => match primary.try_borrow_mut() {
                    Ok(mut writer) => super::super::trusted_composition::serve_staged_primary_pending(
                        &mut writer,
                        policy,
                        pending,
                    ),
                    Err(_) => NativeReadReply {
                        status: 503,
                        body: json!({"error":"primary MCP writer unavailable"}),
                    },
                },
            }),
        }
    }
}
