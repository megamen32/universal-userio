//! Feature-gated transport for the existing finite configured metadata
//! reads and exact pending no-Origin primary MCP subset, no public grant.
use super::{
    combined_selection::{
        combined_runtime::PrivateCombinedReadRuntime, select_current_process_read_and_auth_startup,
    },
    trusted_composition::{configured_metadata_target_supported, NativeReadReply},
};
use serde_json::json;
use std::net::TcpStream;

#[path = "raw_http_head.rs"]
pub(super) mod raw_http_head;
// A single raw read selects one private parser policy.
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_password_login.rs"]
mod password_login;
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_web_session.rs"]
mod web_session_login;
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_frontend.rs"]
mod frontend;
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_self_principal.rs"]
mod self_principal;
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_workspace_claim.rs"]
mod workspace_claim;
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
pub(crate) use workspace_claim::{read_expiring_owner_get_credential,same_writer_expiring_owner_get_credential,read_delete_draft_credential,same_writer_delete_draft_credential,read_patch_draft_credential,same_writer_patch_draft_credential,read_prepare_credential,same_writer_prepare_credential,read_local_create_credential,same_writer_local_create_credential,read_personal_send_credential,same_writer_personal_send_credential,read_local_read_credential,same_writer_local_read_credential};
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_preferences_write.rs"]
mod preferences_write;
#[path="native_raw_context_preference_write.rs"]
mod context_preference_write;
#[path="native_raw_ai_settings_public.rs"]
mod ai_settings_public;
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_auto_reply_rules.rs"]
mod auto_reply_rules;
#[path="native_raw_conversation_account_pin.rs"]
mod conversation_account_pin;
#[path="native_raw_analysis_policy_write.rs"]
mod analysis_policy_write;
#[path="native_raw_secretary_deep.rs"]
mod secretary_deep;
#[path="native_raw_secretary_triage.rs"]
mod secretary_triage;
#[path="native_raw_secretary_progress.rs"]
mod secretary_progress;
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_workspace_automatic_triage.rs"]
mod workspace_automatic_triage;
use raw_http_head::{
    receive_configured_raw_request, receive_dispatch_raw, RawDispatch, RawHeadError, RawRequestHead,
};

/// Opaque ordinary read transport or explicitly selected protected restored
/// stage with actual committed writer. Never constructed from request inputs.
pub struct NativeConfiguredMetadataTransport {
    runtime: TransportRuntime,
}
/// Exact one-response browser session result. No Debug: the redirect cookie
/// carries the newly issued authenticated session credential.
pub enum NativeWebSessionReply {
    Redirect { location:String, cookie:Option<String> },
    Html(Vec<u8>),
    Static { content_type: &'static str, body: Vec<u8> },
    InvalidHtml(Vec<u8>),
    Json(NativeReadReply),
}

/// Exact one admitted archive response, never a generic file or path.
pub enum NativePhoneAudioReply{
    Stream(crate::phone_archive_read::NativePhoneAudioStream),
    Json{reply:NativeReadReply,unsatisfied_size:Option<u64>},
}
enum TransportRuntime {
    Read(PrivateCombinedReadRuntime),
    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "64",
        any(target_env = "gnu", target_env = "musl"),
        feature = "audited-writer-sqlite"
    ))]
    Staged {
        primary: std::cell::RefCell<super::trusted_composition::ActivatedPrimaryStage>,
        policy: crate::auth_startup_config::SelectedAuthStartup,
    },
}

impl TransportRuntime {
    fn read(&self) -> Option<&PrivateCombinedReadRuntime> {
        match self {
            Self::Read(runtime) => Some(runtime),
            #[cfg(all(
                target_os = "linux",
                target_pointer_width = "64",
                any(target_env = "gnu", target_env = "musl"),
                feature = "audited-writer-sqlite"
            ))]
            Self::Staged { .. } => None,
        }
    }
}

/// Exact single-use actual raw TCP request observation, bound to the same
/// retained transport. Header values are private, never logged or exported.
pub struct NativeConfiguredRequest<'a> {
    transport: &'a NativeConfiguredMetadataTransport,
    head: RawRequestHead,
}

impl NativeConfiguredRequest<'_> {
    pub fn method(&self) -> &str {
        self.head.method()
    }

    pub fn raw_target(&self) -> &str {
        self.head.raw_target()
    }
}

/// Opaque one-read request from the explicit raw listener. Its primary
/// variant owns the pending body on the same socket; callers cannot mint
/// one from a method, path, headers, body or declared principal.
pub struct NativeConfiguredDispatchRequest<'transport, 'stream> {
    transport: &'transport NativeConfiguredMetadataTransport,
    request: RawDispatch<'stream>,
}

impl NativeConfiguredDispatchRequest<'_, '_> {
    pub fn method(&self) -> &str {
        match &self.request {
            RawDispatch::Metadata(head) => head.method(),
            RawDispatch::Primary(pending) | RawDispatch::PasswordLogin(pending) | RawDispatch::WebSessionLogin(pending) | RawDispatch::WorkspaceClaim(pending) | RawDispatch::PassiveTelegram(pending) | RawDispatch::PreferencesWrite(pending) | RawDispatch::ContextPreferenceWrite(pending) | RawDispatch::AiSettingsPublic(pending) | RawDispatch::AutoReplyRules(pending) | RawDispatch::ConversationAccountPin(pending) | RawDispatch::AnalysisPolicyWrite(pending) | RawDispatch::SecretaryDeep(pending) | RawDispatch::SecretaryTriage(pending) | RawDispatch::WorkspaceAutomaticTriage(pending) | RawDispatch::SecretaryProgress(pending) | RawDispatch::DraftPatch(pending) | RawDispatch::MessagesPrepare(pending) | RawDispatch::LocalConversationCreate(pending) | RawDispatch::PersonalSend(pending) | RawDispatch::LocalRead(pending) => pending.head().method(),
        }
    }

    pub fn raw_target(&self) -> &str {
        match &self.request {
            RawDispatch::Metadata(head) => head.raw_target(),
            RawDispatch::Primary(pending) | RawDispatch::PasswordLogin(pending) | RawDispatch::WebSessionLogin(pending) | RawDispatch::WorkspaceClaim(pending) | RawDispatch::PassiveTelegram(pending) | RawDispatch::PreferencesWrite(pending) | RawDispatch::ContextPreferenceWrite(pending) | RawDispatch::AiSettingsPublic(pending) | RawDispatch::AutoReplyRules(pending) | RawDispatch::ConversationAccountPin(pending) | RawDispatch::AnalysisPolicyWrite(pending) | RawDispatch::SecretaryDeep(pending) | RawDispatch::SecretaryTriage(pending) | RawDispatch::WorkspaceAutomaticTriage(pending) | RawDispatch::SecretaryProgress(pending) | RawDispatch::DraftPatch(pending) | RawDispatch::MessagesPrepare(pending) | RawDispatch::LocalConversationCreate(pending) | RawDispatch::PersonalSend(pending) | RawDispatch::LocalRead(pending) => pending.head().raw_target(),
        }
    }
}

pub(super) fn receive_refusal(error: RawHeadError) -> NativeReadReply {
    match error {
        RawHeadError::NotLocal => NativeReadReply {
            status: 400,
            body: json!({"error":"local_request_required"}),
        },
        RawHeadError::AmbiguousAuthorization => NativeReadReply {
            status: 503,
            body: json!({"error":"read service unavailable"}),
        },
        RawHeadError::UnsupportedBody => NativeReadReply {
            status: 403,
            body: json!({"error":"forbidden"}),
        },
        RawHeadError::Deadline => NativeReadReply {
            status: 408,
            body: json!({"error":"request_timeout"}),
        },
        _ => NativeReadReply {
            status: 400,
            body: json!({"error":"request_not_supported"}),
        },
    }
}

impl NativeConfiguredMetadataTransport {
    /// Explicit source mode only. No fallback to a different store/policy,
    /// no release/owner identity or dependency readiness inference.
    pub fn from_current_process() -> Result<Self, &'static str> {
        let selection = select_current_process_read_and_auth_startup()
            .map_err(|_| "configured_metadata_unavailable")?;
        let runtime = selection
            .open_combined_read_runtime()
            .map_err(|_| "configured_metadata_unavailable")?;
        Ok(Self {
            runtime: TransportRuntime::Read(runtime),
        })
    }

    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "64",
        any(target_env = "gnu", target_env = "musl"),
        feature = "audited-writer-sqlite"
    ))]
    /// Operator-selected new restored stage only. No configured live DB path
    /// or deployment writer publisher is consulted by this constructor.
    pub fn from_restored_stage(
        backup: &std::path::Path,
        expected_digest: &str,
        stage_directory: &std::path::Path,
        evidence_directory: &std::path::Path,
        intent_digest: &str,
    ) -> Result<Self, &'static str> {
        let policy = crate::auth_startup_config::select_current_process_auth_startup()
            .map_err(|_| "staged auth unavailable")?;
        let mut primary = super::trusted_composition::activate_restored_writer_stage(
            backup,
            expected_digest,
            stage_directory,
            evidence_directory,
            intent_digest,
        )?;
        // A nonempty registry never opens generic direct-principal paths.
        // Only the actual protected fixed ordinary registration can enable
        // this isolated passive transport mode on the retained stage.
        if policy.empty_inbound_registration_witness().is_none() {
            let exists = primary.with_primary(|store,_| {
                crate::owner_read_router::owner_accounts_projection::configured_telegram_account_read::ConfiguredPassiveInboundRegistry::select_current_process(&policy,store)
                    .map(|registry|registry.has_ordinary_passive_entry())
            }).map_err(|_|"staged inbound registration unavailable")?
              .map_err(|_|"staged inbound registration unavailable")?;
            if !exists {return Err("staged inbound registration unavailable");}
        }
        Ok(Self {
            runtime: TransportRuntime::Staged {
                primary: std::cell::RefCell::new(primary),
                policy,
            },
        })
    }

    #[cfg(all(test, target_os = "linux", target_pointer_width = "64", any(target_env = "gnu", target_env = "musl"), feature = "audited-writer-sqlite"))]
    pub(crate) fn fictional_activated_stage(
        primary: super::trusted_composition::ActivatedPrimaryStage,
        policy: crate::auth_startup_config::SelectedAuthStartup,
    ) -> Self {
        Self { runtime: TransportRuntime::Staged { primary: std::cell::RefCell::new(primary), policy } }
    }

    /// Optional exact operator-selected synthetic loopback acceptance on
    /// the already-held stage owner/writer. No HTTP request activates it.
    #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite",feature="sms-native-provider-config"))]
    pub fn poll_staged_sms_acceptance(&self,clock:impl FnMut()->f64)->Result<(),&'static str>{
        match &self.runtime{
            TransportRuntime::Read(_)=>Ok(()),
            TransportRuntime::Staged{primary,..}=>primary.try_borrow_mut().map_err(|_|"SMS worker custody unavailable")?.poll_sms_acceptance(clock),
        }
    }

    fn passive_only(&self) -> bool {
        match &self.runtime {
            TransportRuntime::Read(_) => false,
            #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
            TransportRuntime::Staged{policy,..} => policy.empty_inbound_registration_witness().is_none(),
        }
    }

    /// The actual stream supplies local and remote addresses and exact raw
    /// HTTP bytes. No caller assertion or already-trimmed parser credentials.
    /// Caller must close this stream after the one response.
    pub fn receive_request<'a>(
        &'a self,
        stream: &mut TcpStream,
    ) -> Result<NativeConfiguredRequest<'a>, NativeReadReply> {
        let head = receive_configured_raw_request(stream).map_err(receive_refusal)?;
        Ok(NativeConfiguredRequest {
            transport: self,
            head,
        })
    }

    /// One actual socket head; exact primary POST retains pending body,
    /// all other paths retain existing bodyless metadata policy.
    pub fn receive_dispatch_request<'transport, 'stream>(
        &'transport self,
        stream: &'stream mut TcpStream,
    ) -> Result<NativeConfiguredDispatchRequest<'transport, 'stream>, NativeReadReply> {
        let request = receive_dispatch_raw(stream).map_err(receive_refusal)?;
        Ok(NativeConfiguredDispatchRequest {
            transport: self,
            request,
        })
    }

    /// Consume the one opaque bodyless context request and return exact
    /// ordered bytes from its verified same-owner snapshot. Other paths or a
    /// receipt from another runtime cannot use this transport effect.
    pub fn serve_context_wire_received(
        &self,
        request: NativeConfiguredDispatchRequest<'_, '_>,
    ) -> Result<Vec<u8>, NativeReadReply> {
        let forbidden = || NativeReadReply {
            status: 403,
            body: json!({"error":"forbidden"}),
        };
        if !std::ptr::eq(self, request.transport) || self.passive_only() {
            return Err(forbidden());
        }
        let RawDispatch::Metadata(head) = request.request else {
            return Err(forbidden());
        };
        if head.method() != "GET" || head.raw_target() != "/v1/preferences/context" {
            return Err(forbidden());
        }
        let headers: Vec<_> = head.header_pairs().collect();
        #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
        if let TransportRuntime::Staged {primary,policy}=&self.runtime {
            let unavailable=||NativeReadReply{status:503,body:json!({"error":"read service unavailable"})};
            let stage=primary.try_borrow().map_err(|_|unavailable())?;
            return stage.with_read_runtime(|runtime|runtime.serve_stage_raw_context(policy,head.method(),head.raw_target(),&headers))
                .map_err(|_|unavailable())?;
        }
        let Some(runtime) = self.runtime.read() else {
            return Err(forbidden());
        };
        runtime.serve_private_configured_context_wire(head.method(), head.raw_target(), &headers)
    }

    /// Consume that same opaque request once. An exact primary request
    /// always receives the private admission outcome (including refusal),
    /// never falls back to another method/principal/route. Bodyless requests
    /// delegate to the unchanged configured metadata dispatch.
    pub fn serve_web_session_received(&self,request:NativeConfiguredDispatchRequest<'_, '_>)->NativeWebSessionReply {
        let unavailable=|| NativeWebSessionReply::Json(NativeReadReply{status:503,body:json!({"error":"login service unavailable"})});
        if !std::ptr::eq(self,request.transport) || self.passive_only() {
            return NativeWebSessionReply::Json(NativeReadReply{status:403,body:json!({"error":"forbidden"})});
        }
        let RawDispatch::WebSessionLogin(pending)=request.request else {return unavailable();};
        match &self.runtime {
            TransportRuntime::Read(_)=>unavailable(),
            #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
            TransportRuntime::Staged{primary,..}=>match primary.try_borrow_mut() {
                Ok(mut stage)=>stage.with_primary(|store,writer|web_session_login::serve_web_session(pending,store,writer)).unwrap_or_else(|_|unavailable()),
                Err(_)=>unavailable(),
            },
        }
    }

    pub fn serve_web_lifecycle_received(&self,request:NativeConfiguredDispatchRequest<'_, '_>)->NativeWebSessionReply {
        let unavailable=|| NativeWebSessionReply::Json(NativeReadReply{status:503,body:json!({"error":"login service unavailable"})});
        if !std::ptr::eq(self,request.transport) || self.passive_only() {
            return NativeWebSessionReply::Json(NativeReadReply{status:403,body:json!({"error":"forbidden"})});
        }
        let RawDispatch::Metadata(head)=request.request else {return unavailable();};
        match &self.runtime {
            TransportRuntime::Read(_)=>NativeWebSessionReply::Json(if head.method()=="GET" {NativeReadReply{status:404,body:json!({"error":"route_not_available"})}} else {NativeReadReply{status:405,body:json!({"error":"method_not_allowed"})}}),
            #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
            TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut() {
                Ok(mut stage)=>stage.with_primary(|store,_|web_session_login::serve_web_lifecycle(&head,policy,store)).unwrap_or_else(|_|unavailable()),
                Err(_)=>unavailable(),
            },
        }
    }

    pub fn is_phone_audio_target(raw:&str)->bool{
        #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
        {crate::primary_write_transaction::direct_phone_audio_target(raw).is_some()}
        #[cfg(not(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite")))]
        {let _=raw;false}
    }
    pub fn serve_phone_audio_received(&self,request:NativeConfiguredDispatchRequest<'_,'_>)->NativePhoneAudioReply{
        let error=|status,error:&str|NativePhoneAudioReply::Json{reply:NativeReadReply{status,body:json!({"error":error})},unsatisfied_size:None};
        if !std::ptr::eq(self,request.transport)||self.passive_only(){return error(403,"forbidden");}
        let RawDispatch::Metadata(head)=request.request else{return error(405,"method not allowed");};
        if head.method()!="GET"||!Self::is_phone_audio_target(head.raw_target()){return error(404,"not found");}
        match &self.runtime{
            TransportRuntime::Read(_)=>error(503,"call recording unavailable"),
            #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
            TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                Ok(mut stage)=>{
                    let headers:Vec<_>=head.header_pairs().collect();
                    match stage.with_primary(|store,writer|crate::primary_write_transaction::serve_direct_phone_audio(store,writer,policy,head.raw_target(),&headers)){
                        Ok(Ok(stream))=>NativePhoneAudioReply::Stream(stream),
                        Ok(Err((reply,unsatisfied_size)))=>NativePhoneAudioReply::Json{reply,unsatisfied_size},
                        Err(_)=>error(503,"call recording unavailable"),
                    }
                }
                Err(_)=>error(503,"call recording unavailable"),
            },
        }
    }

    pub fn serve_frontend_received(&self,request:NativeConfiguredDispatchRequest<'_, '_>)->NativeWebSessionReply {
        let unavailable=|| NativeWebSessionReply::Json(NativeReadReply{status:503,body:json!({"error":"frontend service unavailable"})});
        if !std::ptr::eq(self,request.transport) || self.passive_only() {
            return NativeWebSessionReply::Json(NativeReadReply{status:403,body:json!({"error":"forbidden"})});
        }
        let RawDispatch::Metadata(head)=request.request else {return unavailable();};
        match &self.runtime {
            TransportRuntime::Read(_)=>NativeWebSessionReply::Json(NativeReadReply{status:404,body:json!({"error":"route_not_available"})}),
            #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
            TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut() {
                Ok(mut stage)=>stage.with_primary(|store,_|frontend::serve_frontend(&head,policy,store)).unwrap_or_else(|_|unavailable()),
                Err(_)=>unavailable(),
            },
        }
    }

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
                    Ok(mut writer) => super::trusted_composition::serve_staged_primary_pending(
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

    /// Consume that exact observation once. Only the explicit finite closed
    /// route set uses the existing positive credential verification and
    /// admission/serve. Unsupported raw targets return None for the existing
    /// probe/404/405 policy; no alternate route or inferred permission.
    pub fn serve_received(&self, request: NativeConfiguredRequest<'_>) -> Option<NativeReadReply> {
        if !std::ptr::eq(self, request.transport) {
            return Some(NativeReadReply {
                status: 403,
                body: json!({"error":"forbidden"}),
            });
        }
        #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
        if request.head.method()=="GET" && crate::primary_write_transaction::expiring_owner_get_target(request.head.raw_target()) {
            if self.passive_only(){return Some(NativeReadReply{status:403,body:json!({"error":"forbidden"})});}
            if let TransportRuntime::Staged{primary,policy}=&self.runtime{
                let unavailable=||NativeReadReply{status:503,body:json!({"error":"conversation detail unavailable"})};
                let headers:Vec<_>=request.head.header_pairs().collect();
                return Some(match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|crate::primary_write_transaction::serve_direct_http_expiring_owner_get(store,writer,policy,request.head.raw_target(),&headers)).unwrap_or_else(|_|unavailable()),
                    Err(_)=>unavailable(),
                });
            }
        }
        #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
        if request.head.method()=="DELETE" && crate::primary_write_transaction::direct_delete_draft_id(request.head.raw_target()).is_some() {
            if self.passive_only(){return Some(NativeReadReply{status:403,body:json!({"error":"forbidden"})});}
            if let TransportRuntime::Staged{primary,policy}=&self.runtime{
                let unavailable=||NativeReadReply{status:503,body:json!({"error":"draft writer unavailable"})};
                let headers:Vec<_>=request.head.header_pairs().collect();
                return Some(match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|crate::primary_write_transaction::serve_direct_http_delete_draft(store,writer,policy,request.head.raw_target(),&headers)).unwrap_or_else(|_|unavailable()),
                    Err(_)=>unavailable(),
                });
            }
        }
        if !configured_metadata_target_supported(request.head.raw_target()) {
            return None;
        }
        if self.passive_only() {
            return Some(NativeReadReply{status:403,body:json!({"error":"forbidden"})});
        }
        let headers: Vec<_> = request.head.header_pairs().collect();
        #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
        if let TransportRuntime::Staged {primary,policy} = &self.runtime {
            if request.head.method()=="GET" && request.head.raw_target()=="/v1/connection-principal" {
                let refused=||NativeReadReply{status:503,body:json!({"error":"read service unavailable"})};
                return Some(match primary.try_borrow_mut() {
                    Ok(mut stage)=>stage.with_primary(|store,_|self_principal::serve_self_principal(store,policy,&headers))
                        .unwrap_or_else(|_|refused()),
                    Err(_)=>refused(),
                });
            }
            let unavailable=||NativeReadReply{status:503,body:json!({"error":"read service unavailable"})};
            return Some(match primary.try_borrow() {
                Ok(stage)=>stage.with_read_runtime(|runtime|runtime.serve_stage_raw_request(policy,request.head.method(),request.head.raw_target(),&headers))
                    .unwrap_or_else(|_|unavailable()),
                Err(_)=>unavailable(),
            });
        }
        let Some(runtime) = self.runtime.read() else {
            return None;
        };
        Some(runtime.serve_private_configured_request(
            request.head.method(),
            request.head.raw_target(),
            &headers,
        ))
    }
}

#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
fn serve_passive_telegram_pending(
    stage:&mut super::trusted_composition::ActivatedPrimaryStage,
    policy:&crate::auth_startup_config::SelectedAuthStartup,
    pending:raw_http_head::PendingPrimaryMcp<'_>,
)->NativeReadReply {
    use crate::configured_owner_principal::{commit_passive_telegram_with_body,PassiveIngressOutcome,InboundWriteError};
    let forbidden=||NativeReadReply{status:403,body:json!({"error":"inbound_scope_denied"})};
    let head=pending.head();
    let headers:Vec<_>=head.header_pairs().collect();
    if headers.iter().any(|(name,_)|matches!(name.to_ascii_lowercase().as_str(),"origin"|"cookie")) {
        return forbidden();
    }
    let bearer:Vec<String>=headers.iter().filter(|(name,_)|name.eq_ignore_ascii_case("authorization")).map(|(_,value)|(*value).to_owned()).collect();
    if bearer.len()!=1 {return forbidden();}
    let authorization:Vec<&str>=bearer.iter().map(String::as_str).collect();
    let mut raw_refusal=None;
    let result=commit_passive_telegram_with_body(stage,policy,"POST","/v1/messages",&authorization,|| {
        let message=pending.read_body().map_err(|error| {
            raw_refusal=Some(receive_refusal(error));
            InboundWriteError::Unsupported
        })?;
        serde_json::from_slice::<serde_json::Value>(message.body()).map_err(|_|InboundWriteError::Unsupported)
    });
    if let Some(reply)=raw_refusal {return reply;}
    match result {
        Ok(PassiveIngressOutcome::Committed(body))=>NativeReadReply{status:202,body},
        Ok(PassiveIngressOutcome::NoConfiguredMatch)|Err(InboundWriteError::Scope|InboundWriteError::Conflict|InboundWriteError::Unsupported)=>forbidden(),
        Err(InboundWriteError::Storage(_)|InboundWriteError::Readback)=>NativeReadReply{status:503,body:json!({"error":"inbound service unavailable"})},
    }
}

#[cfg(test)]
#[path = "native_raw_configured_transport_tests.rs"]
mod tests;
