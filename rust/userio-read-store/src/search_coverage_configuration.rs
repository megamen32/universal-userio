//! Dormant exact non-secret semantic configuration identity for the legacy
//! search coverage cache key. This is not semantic readiness, index proof,
//! limits/credential resolution, a provider connection or query execution.
use super::{
    configured_only, unavailable, BoundConfiguredSearch, NativeReadReply,
    PrivateCombinedReadRuntime,
};
use crate::{
    configured_owner_principal::VerifiedConfiguredOwner,
    read_contract::decimal,
    search_coverage_projection::CoverageConfiguration,
    search_request_params::{integer, python_strip},
    ReadStore,
};
use sha2::{Digest, Sha256};
use std::ffi::OsString;

// Only the existing identity-relevant deployment fields. No token, key,
// CA path, actual provider access or general environment enumeration.
const DEPLOYMENT_NAMES: [&str; 8] = [
    "USERIO_SEARCH_QDRANT_URL",
    "USERIO_SEARCH_QDRANT_COLLECTION",
    "USERIO_SEARCH_EMBEDDING_URL",
    "USERIO_SEARCH_EMBEDDING_MODEL",
    "USERIO_SEARCH_EMBEDDING_DIMENSIONS",
    "USERIO_SEARCH_RESPONSE_IDENTITY_VERSION",
    "USERIO_SEARCH_EXPECTED_HTTP_MODEL",
    "USERIO_SEARCH_EXPECTED_MESH_MODEL",
];
const DEFAULT_DIMENSIONS: &str = "2048";

// Actual process-selected values are private and deliberately not Debug or
// serializable. Only the derived fingerprint (or absence) ever leaves here.
struct SelectedCoverageDefaults {
    values: [String; 8],
}

fn select_defaults(
    mut select: impl FnMut(&str) -> Option<OsString>,
) -> Result<SelectedCoverageDefaults, NativeReadReply> {
    let mut values: [String; 8] = Default::default();
    for (slot, name) in values.iter_mut().zip(DEPLOYMENT_NAMES) {
        if let Some(value) = select(name) {
            *slot = value.into_string().map_err(|_| unavailable())?;
        }
    }
    Ok(SelectedCoverageDefaults { values })
}

fn select_current_process_defaults() -> Result<SelectedCoverageDefaults, NativeReadReply> {
    // Match the legacy per-request environment selection, without reading
    // unrelated or secret values. Invalid encoding is not known absence.
    select_defaults(|name| std::env::var_os(name))
}

#[derive(Default)]
struct SavedCoverageFields {
    endpoints: [String; 4],
    dimensions: String,
}

// Select only the fields used in the existing identity computation. No
// credentials, raw configuration result, user-supplied key or separate open.
fn read_saved_fields<'store>(
    store: &'store ReadStore,
    owner: &VerifiedConfiguredOwner<'store>,
) -> Result<SavedCoverageFields, NativeReadReply> {
    let configured_owner = owner.current_identity(store).map_err(|_| unavailable())?;
    read_saved_owner_fields(store, configured_owner.user_id())
}

// Called only after actual retained principal admission for the exact owner.
fn read_saved_owner_fields(
    store: &ReadStore,
    owner_id: &str,
) -> Result<SavedCoverageFields, NativeReadReply> {
    let mut statement = store
        .connection
        .prepare(
            "SELECT qdrant_url,qdrant_collection,embedding_url,embedding_model,
                CAST(dimensions AS TEXT)
         FROM main.user_search_settings WHERE user_id=?1 COLLATE BINARY LIMIT 2",
        )
        .map_err(|_| unavailable())?;
    let mut rows = statement.query([owner_id]).map_err(|_| unavailable())?;
    let Some(row) = rows.next().map_err(|_| unavailable())? else {
        return Ok(SavedCoverageFields::default());
    };
    let mut fields = SavedCoverageFields::default();
    for (index, slot) in fields.endpoints.iter_mut().enumerate() {
        *slot = row
            .get::<_, Option<String>>(index)
            .map_err(|_| unavailable())?
            .unwrap_or_default();
    }
    fields.dimensions = row
        .get::<_, Option<String>>(4)
        .map_err(|_| unavailable())?
        .unwrap_or_default();
    if rows.next().map_err(|_| unavailable())?.is_some() {
        return Err(unavailable());
    }
    Ok(fields)
}

// Legacy int(saved or env or 2048), invalid/nonpositive -> 2048.
// The existing Python-integer syntax check retains the 4300 digit bound.
// Reconstruct positive canonical decimal without truncating large magnitudes:
// the fingerprint needs str(int), not arithmetic or a bounded dimension.
fn canonical_dimensions(saved: &str, environment: &str) -> String {
    let raw = if !saved.is_empty() {
        saved
    } else if !environment.is_empty() {
        environment
    } else {
        DEFAULT_DIMENSIONS
    };
    match integer(raw) {
        Some((false, magnitude)) if magnitude > 0 => {
            let digits: String = raw
                .trim()
                .chars()
                .filter_map(decimal)
                .map(|digit| char::from(b'0' + digit as u8))
                .collect();
            digits.trim_start_matches('0').to_owned()
        }
        _ => DEFAULT_DIMENSIONS.to_owned(),
    }
}

// Keep only the exact collection and derived identity for the private
// namespace observation. Endpoints/model fields remain local to projection.
#[derive(Eq, PartialEq)]
struct ConfiguredCoverageIdentity {
    fingerprint: String,
    collection: String,
}

fn effective_coverage_field<'a>(
    saved: &'a SavedCoverageFields,
    deployment: &'a SelectedCoverageDefaults,
    index: usize,
) -> &'a str {
    let own = python_strip(&saved.endpoints[index]);
    if own.is_empty() {
        python_strip(&deployment.values[index])
    } else {
        own
    }
}

fn effective_identity(
    saved: &SavedCoverageFields,
    deployment: &SelectedCoverageDefaults,
) -> Result<Option<ConfiguredCoverageIdentity>, NativeReadReply> {
    // Configured service principal is exactly legacy store.owner(): its
    // saved empty values inherit the selected deployment defaults.
    let fields: [&str; 4] = std::array::from_fn(|i| effective_coverage_field(saved, deployment, i));
    if fields.iter().any(|field| field.is_empty()) {
        return Ok(None);
    }
    let dimensions = canonical_dimensions(&saved.dimensions, &deployment.values[4]);
    // The existing Python uses a literal backslash+zero, NOT a NUL byte.
    let mut material = [fields[0], fields[1], fields[2], fields[3], &dimensions].join(r"\0");
    let version = python_strip(&deployment.values[5]);
    if !version.is_empty() {
        let identity = [
            version,
            python_strip(&deployment.values[6]),
            python_strip(&deployment.values[7]),
        ];
        material.push_str(r"\0response-identity:");
        material.push_str(&serde_json::to_string(&identity).map_err(|_| unavailable())?);
    }
    let digest = format!("{:x}", Sha256::digest(material.as_bytes()));
    Ok(Some(ConfiguredCoverageIdentity {
        fingerprint: digest[..32].to_owned(),
        collection: fields[1].to_owned(),
    }))
}

#[cfg(test)]
fn effective_fingerprint(
    saved: &SavedCoverageFields,
    deployment: &SelectedCoverageDefaults,
) -> Result<Option<String>, NativeReadReply> {
    Ok(effective_identity(saved, deployment)?.map(|identity| identity.fingerprint))
}

/// Single-request configuration identity bound to actual retained proof.
/// No raw field, owner, token, endpoint or generic capability getter.
pub(super) struct ObservedSearchCoverageConfiguration<'borrow, 'store, 'request> {
    runtime: &'borrow PrivateCombinedReadRuntime,
    bound: &'borrow BoundConfiguredSearch<'store, 'request>,
    identity: Option<ConfiguredCoverageIdentity>,
}

impl ObservedSearchCoverageConfiguration<'_, '_, '_> {
    /// Existing projection identity for this exact request only. This is not
    /// proof of full semantic settings, indexing, cached count or readiness.
    pub(super) fn rechecked_configuration(
        &self,
    ) -> Result<CoverageConfiguration<'_>, NativeReadReply> {
        self.runtime.recheck_private_retained_search(self.bound)?;
        Ok(match self.identity.as_ref() {
            Some(identity) => CoverageConfiguration::Configured {
                fingerprint: &identity.fingerprint,
            },
            None => CoverageConfiguration::NotConfigured,
        })
    }
}

impl PrivateCombinedReadRuntime {
    /// Dormant actual producer. Recheck exact retained search admission before
    /// selecting identity-relevant deployment defaults or reading the exact
    /// owner's row on the retained store. No arbitrary inputs to selection.
    pub(super) fn observe_private_search_coverage_configuration<'borrow, 'store, 'request>(
        &'borrow self,
        bound: &'borrow BoundConfiguredSearch<'store, 'request>,
    ) -> Result<ObservedSearchCoverageConfiguration<'borrow, 'store, 'request>, NativeReadReply>
    {
        self.recheck_private_retained_search(bound)?;
        let deployment = select_current_process_defaults()?;
        self.observe_with_selected_coverage_defaults(bound, &deployment)
    }

    fn observe_with_selected_coverage_defaults<'borrow, 'store, 'request>(
        &'borrow self,
        bound: &'borrow BoundConfiguredSearch<'store, 'request>,
        deployment: &SelectedCoverageDefaults,
    ) -> Result<ObservedSearchCoverageConfiguration<'borrow, 'store, 'request>, NativeReadReply>
    {
        self.recheck_private_retained_search(bound)?;
        let (runtime, _policy) = self.retained_pair();
        let store = runtime.service().store();
        let verified = configured_only(&bound.inner)?;
        let saved = read_saved_fields(store, verified)?;
        let identity = effective_identity(&saved, deployment)?;
        self.recheck_private_retained_search(bound)?;
        Ok(ObservedSearchCoverageConfiguration {
            runtime: self,
            bound,
            identity,
        })
    }
}

#[path = "search_text_coverage_cache.rs"]
mod text_coverage_cache;
pub(in crate::read_process_startup::trusted_composition) use text_coverage_cache::TextCoverageCache;

/// Complete exact MCP text page plus real legacy coverage from the retained process cache.
#[cfg(feature = "raw-http-transport")]
pub(in crate::read_process_startup::trusted_composition) fn primary_exact_mcp_search(
    store: &ReadStore,
    cache: &std::cell::RefCell<TextCoverageCache>,
    pair: &super::super::primary_mcp_admission::PrimaryPrincipalPair<'_, '_>,
    tool: super::super::primary_mcp_admission::PrimaryReadTool,
    arguments: &serde_json::Value,
) -> Result<serde_json::Value, NativeReadReply> {
    use crate::search_attachment_exact::combined_final::mcp_request::{
        primary_exact_conversation_page, primary_exact_page, primary_is_conversation_text,
        primary_is_literal_id, primary_literal_id_page, LiteralIdError,
    };
    use crate::search_coverage_projection::{project_search_coverage, TextCoverageFacts};
    let literal = primary_is_literal_id(arguments).map_err(|_| unavailable())?;
    let conversations = primary_is_conversation_text(arguments).map_err(|_| unavailable())?;
    let summary_metadata = literal || conversations;
    let require_download = !summary_metadata;
    let identity = pair.current_exact_search_owner(store, tool)?;
    let owner = crate::AdmittedOwner::from_admission(&identity).ok_or_else(unavailable)?;
    let snapshot = store
        .connection
        .unchecked_transaction()
        .map_err(|_| unavailable())?;
    let capabilities =
        pair.exact_search_capabilities(store, owner.user_id(), &snapshot, require_download, tool)?;
    let saved = read_saved_owner_fields(store, owner.user_id())?;
    if effective_identity(&saved, &select_current_process_defaults()?)?.is_some()
        || summary_metadata
            && !semantic_query_request::literal_lookup_semantic_disabled(store, owner.user_id())?
    {
        return Err(unavailable());
    }
    snapshot.commit().map_err(|_| unavailable())?;
    let page = if literal {
        match primary_literal_id_page(store, &owner, arguments) {
            Ok(page) => page,
            Err(LiteralIdError::Ambiguous) => {
                let recheck = store
                    .connection
                    .unchecked_transaction()
                    .map_err(|_| unavailable())?;
                pair.exact_search_capabilities(store, owner.user_id(), &recheck, false, tool)?;
                recheck.commit().map_err(|_| unavailable())?;
                return Ok(
                    serde_json::json!({"ok":false,"error":"message_id is ambiguous; provide channel"}),
                );
            }
            Err(LiteralIdError::Unavailable) => return Err(unavailable()),
        }
    } else if conversations {
        primary_exact_conversation_page(store, &owner, capabilities, arguments)
            .map_err(|_| unavailable())?
    } else {
        primary_exact_page(store, &owner, capabilities, arguments).map_err(|_| unavailable())?
    };
    let snapshot = store
        .connection
        .unchecked_transaction()
        .map_err(|_| unavailable())?;
    let observed =
        pair.exact_search_capabilities(store, owner.user_id(), &snapshot, require_download, tool)?;
    if conversations && observed.download != capabilities.download {
        return Err(unavailable());
    }
    let mut cache = cache.try_borrow_mut().map_err(|_| unavailable())?;
    let mut pending = cache.observe_admitted_text_in_snapshot(
        store,
        &owner,
        &snapshot,
        None,
        std::time::Instant::now(),
    )?;
    let saved = read_saved_owner_fields(store, owner.user_id())?;
    if effective_identity(&saved, &select_current_process_defaults()?)?.is_some()
        || summary_metadata
            && !semantic_query_request::literal_lookup_semantic_disabled(store, owner.user_id())?
    {
        return Err(unavailable());
    }
    let scope = page.scope.iter().map(String::as_str).collect::<Vec<_>>();
    let coverage = project_search_coverage(
        &owner,
        CoverageConfiguration::NotConfigured,
        &scope,
        Some(&TextCoverageFacts {
            owner: owner.user_id(),
            fingerprint: None,
            messages: pending.counts.messages,
            conversations: pending.counts.conversations,
            age: pending.age,
        }),
        None,
        None,
    )
    .map_err(|_| unavailable())?;
    snapshot.commit().map_err(|_| unavailable())?;
    // Do not publish a count or page if a token was revoked/restricted or
    // configured ownership changed while evaluating the retained snapshots.
    if pair.current_exact_search_owner(store, tool)? != owner.user_id() {
        return Err(unavailable());
    }
    let snapshot = store
        .connection
        .unchecked_transaction()
        .map_err(|_| unavailable())?;
    let observed =
        pair.exact_search_capabilities(store, owner.user_id(), &snapshot, require_download, tool)?;
    if conversations && observed.download != capabilities.download {
        return Err(unavailable());
    }
    let saved = read_saved_owner_fields(store, owner.user_id())?;
    if effective_identity(&saved, &select_current_process_defaults()?)?.is_some()
        || summary_metadata
            && !semantic_query_request::literal_lookup_semantic_disabled(store, owner.user_id())?
    {
        return Err(unavailable());
    }
    snapshot.commit().map_err(|_| unavailable())?;
    cache.publish_text(&mut pending);
    let next = page
        .offset
        .checked_add(page.results.len() as i64)
        .ok_or_else(unavailable)?;
    let semantic = if summary_metadata {
        serde_json::json!({"available":false,"enabled":false,"model":"","collection":"","dimensions":0})
    } else {
        serde_json::json!({"available":false,"reason":page.semantic_reason})
    };
    Ok(
        serde_json::json!({"ok":true,"scope":page.scope_name,"results":page.results,"offset":page.offset,"limit":page.limit,
        "next_offset":next,"mode_used":page.mode_used,"semantic":semantic,"coverage":coverage}),
    )
}

/// Direct REST message envelope from the actual retained read proof and
/// cache. No MCP envelope, provider claim or caller-supplied coverage.
pub(in crate::read_process_startup::trusted_composition) fn direct_exact_http_message_search(
    store:&ReadStore,cache:&std::cell::RefCell<TextCoverageCache>,
    owner:&crate::AdmittedOwner<'_>,capabilities:crate::verified_read_admission::VerifiedCapabilityMask,
    query:&[(&str,&str)],
)->Result<serde_json::Value,NativeReadReply>{
    use crate::{search_coverage_projection::{project_search_coverage,TextCoverageFacts},search_request_params::{prepare_rest_message_search,VerifiedSearchQuery,SearchMatchType},
        search_exact_page::ExactTextScope,workspace_chat_policy::ReadCapabilityFact};
    use userio_core::{search_normalized_terms::prepare_normalized_query,search_raw_normalize::normalize_search_text};
    let (prepared,hybrid)=prepare_rest_message_search(VerifiedSearchQuery{owner,read:capabilities.read,decoded_query:query},query)
        .map_err(|error|{let (status,error)=error.response();NativeReadReply{status,body:serde_json::json!({"error":error})}})?;
    let recheck=|db:&rusqlite::Connection|{
        let actual=crate::owner_read_router::observed_direct_capabilities(db,owner.user_id()).map_err(|_|unavailable())?;
        if !actual.read()||actual.download()!=capabilities.download{return Err(unavailable());}
        let saved=read_saved_owner_fields(store,owner.user_id())?;
        if effective_identity(&saved,&select_current_process_defaults()?)?.is_some(){return Err(unavailable());}
        Ok(())
    };
    let initial=store.connection.unchecked_transaction().map_err(|_|unavailable())?;
    recheck(&initial)?;
    initial.commit().map_err(|_|unavailable())?;
    let normalized=normalize_search_text(prepared.text);
    let terms=prepare_normalized_query(&normalized).map_err(|_|unavailable())?;
    let mut results=if let Some(terms)=terms.as_ref(){
        if terms.requires_unindexed(){return Err(unavailable());}
        if capabilities.download {
            crate::search_attachment_exact::combined_final::mcp_request::direct_exact_page(store,&prepared,capabilities).map_err(|_|unavailable())?
        }else{
            store.exact_search_text_page(owner,ExactTextScope{source:prepared.source.as_deref(),account_ref:prepared.account_ref,
                conversation_ids:prepared.conversation_ids.as_deref()},prepared.text,i64::from(prepared.limit),prepared.offset,"https://msg.bezrabotnyi.com").map_err(|_|unavailable())?
        }
    }else{Vec::new()};
    let snapshot=store.connection.unchecked_transaction().map_err(|_|unavailable())?;
    recheck(&snapshot)?;
    if let Some(terms)=terms.as_ref(){
        if prepared.match_type!=SearchMatchType::Exact && results.len()<usize::from(prepared.limit){
            let mut fuzzy=message_fuzzy::complete_page(store,&prepared,terms,&results).map_err(|_|unavailable())?;
            results.append(&mut fuzzy);
            results.truncate(usize::from(prepared.limit));
        }
    }
    for item in &mut results{
        let id=item.get("conversation_id").and_then(serde_json::Value::as_str).ok_or_else(unavailable)?;
        let policy=ReadStore::workspace_policy_for_conversation_id_in_snapshot(owner,id,ReadCapabilityFact::Enabled,&snapshot).map_err(|_|unavailable())?;
        crate::search_private_entry::attach_search_analysis_policy(item,policy).map_err(|_|unavailable())?;
    }
    let mut cache=cache.try_borrow_mut().map_err(|_|unavailable())?;
    let mut pending=cache.observe_admitted_text_in_snapshot(store,owner,&snapshot,None,std::time::Instant::now())?;
    let coverage=project_search_coverage(owner,CoverageConfiguration::NotConfigured,prepared.conversation_ids.as_deref().unwrap_or(&[]),
        Some(&TextCoverageFacts{owner:owner.user_id(),fingerprint:None,messages:pending.counts.messages,conversations:pending.counts.conversations,age:pending.age}),
        None,None).map_err(|_|unavailable())?;
    recheck(&snapshot)?;
    snapshot.commit().map_err(|_|unavailable())?;
    cache.publish_text(&mut pending);
    let semantic=if terms.is_none(){serde_json::json!({"available":false})}else{serde_json::json!({"available":false,"reason":if hybrid{"not_configured"}else{"not_requested"}})};
    Ok(serde_json::json!({"results":results,"scope":"message","coverage":coverage,"semantic":semantic,"mode_used":if terms.is_some(){"text"}else{"none"}}))
}

#[path = "search_retained_exact_handler.rs"]
mod retained_exact_handler;

#[path = "semantic_namespace_observation.rs"]
mod semantic_namespace_observation;

#[path = "semantic_query_request.rs"]
mod semantic_query_request;

#[path = "semantic_unconfigured_response.rs"]
mod semantic_unconfigured_response;

#[cfg(test)]
#[path = "search_coverage_configuration_tests.rs"]
mod tests;

#[path = "search_direct_message_fuzzy.rs"]
mod message_fuzzy;

// Ordinary personal or configured direct owner metadata, no provider probe or
// raw key access. Configured semantic readiness requires its actual receipt;
// the unconfigured branch returns exactly the legacy local read projection.
pub(in crate::read_process_startup::trusted_composition) fn direct_search_public_metadata(store:&ReadStore,owner:&crate::AdmittedOwner<'_>,index:bool)->Result<serde_json::Value,NativeReadReply>{
    use serde_json::{json,Value};
    let snapshot=store.connection.unchecked_transaction().map_err(|_|unavailable())?;
    if !crate::owner_read_router::observed_direct_capabilities(&snapshot,owner.user_id()).map_err(|_|unavailable())?.read(){return Err(unavailable());}
    let service_owner:String=snapshot.query_row("SELECT u.id FROM settings s JOIN users u ON u.id=s.value WHERE s.key='service_owner_user_id'",[],|r|r.get(0)).map_err(|_|unavailable())?;
    let defaults=if service_owner==owner.user_id(){select_current_process_defaults()?}else{select_defaults(|_|None)?};
    let saved=read_saved_owner_fields(store,owner.user_id())?;
    if effective_identity(&saved,&defaults)?.is_some(){return Err(unavailable());}
    let mut statement=snapshot.prepare("SELECT CAST(enabled AS TEXT),COALESCE(qdrant_url,''),COALESCE(qdrant_collection,''),COALESCE(embedding_url,''),COALESCE(embedding_model,''),COALESCE(dimensions,0),COALESCE(priority_conversations,''),COALESCE(length(qdrant_token)>0,0),COALESCE(length(embedding_token)>0,0),COALESCE(limits_json,'') FROM user_search_settings WHERE user_id=?1 COLLATE BINARY LIMIT 2").map_err(|_|unavailable())?;
    let mut rows=statement.query([owner.user_id()]).map_err(|_|unavailable())?;
    let mut public=json!({"enabled":false,"qdrant_url":"","qdrant_collection":"","embedding_url":"","embedding_model":"","dimensions":0,"priority_conversations":[],"has_qdrant_key":false,"has_embedding_key":false,"limits":{}});
    if let Some(row)=rows.next().map_err(|_|unavailable())?{
        let enabled:String=row.get(0).map_err(|_|unavailable())?;
        let priority:String=row.get(6).map_err(|_|unavailable())?;
        let limits:String=row.get(9).map_err(|_|unavailable())?;
        if priority.len()>128*1024||limits.len()>128*1024{return Err(unavailable());}
        let mut decoded=Value::String(limits);
        for _ in 0..32{
            let Value::String(raw)=&decoded else{break;};
            decoded=serde_json::from_str(raw).unwrap_or(Value::Null);
        }
        let limits=if decoded.is_object(){decoded}else{json!({})};
        public=json!({"enabled":matches!(enabled.as_str(),"1"|"true"|"True"),"qdrant_url":row.get::<_,String>(1).map_err(|_|unavailable())?,
            "qdrant_collection":row.get::<_,String>(2).map_err(|_|unavailable())?,"embedding_url":row.get::<_,String>(3).map_err(|_|unavailable())?,
            "embedding_model":row.get::<_,String>(4).map_err(|_|unavailable())?,"dimensions":row.get::<_,i64>(5).map_err(|_|unavailable())?,
            "priority_conversations":priority.split(',').filter(|s|!s.is_empty()).collect::<Vec<_>>(),
            "has_qdrant_key":row.get::<_,bool>(7).map_err(|_|unavailable())?,"has_embedding_key":row.get::<_,bool>(8).map_err(|_|unavailable())?,"limits":limits});
    }
    if rows.next().map_err(|_|unavailable())?.is_some(){return Err(unavailable());}
    drop(rows);drop(statement);
    let response=if index{
        // Nonempty scope also reads the exact vector namespace even when
        // disabled in legacy. Do not fabricate that scoped receipt.
        if public["priority_conversations"]!=json!([]){return Err(unavailable());}
        let messages:i64=snapshot.query_row("SELECT COUNT(*) FROM messages WHERE user_id=?1 AND deleted_at IS NULL AND length(trim(coalesce(body,'')))>0",[owner.user_id()],|r|r.get(0)).map_err(|_|unavailable())?;
        let conversations:i64=snapshot.query_row("SELECT COUNT(*) FROM conversations WHERE user_id=?1",[owner.user_id()],|r|r.get(0)).map_err(|_|unavailable())?;
        json!({"text":{"messages":messages,"conversations":conversations,"exact":true},
            "semantic":{"available":false,"reason":"not_configured","enabled":false,"collection":effective_coverage_field(&saved,&defaults,1),"model":effective_coverage_field(&saved,&defaults,3)},
            "scope":{"conversation_ids":[]},"text_only":true})
    }else{public};
    snapshot.commit().map_err(|_|unavailable())?;
    Ok(response)
}
