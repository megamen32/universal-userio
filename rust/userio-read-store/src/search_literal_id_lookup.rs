//! Actual exact live ID search, independent of the lexical index. The
//! parent retains owner read admission and real coverage; no download,
//! candidate FTS, provider lookup, or stale index requirement.
use super::{McpSearchOptions, PrimaryExactPage};
use crate::{
    conversation_identity::lookup_conversation_identity,
    search_routing::{SearchRouting, SearchRoutingLocator},
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use userio_core::{
    search_hit_composition::{prepare_and_project_search_hit, SearchHitRow},
    source_projection::Routing,
};

#[derive(Debug)]
pub(crate) enum LiteralIdError {
    Unavailable,
    Ambiguous,
}
impl From<rusqlite::Error> for LiteralIdError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}

const SOURCE_SCOPE:&str=" AND (?3 IS NULL OR CASE
    WHEN ?3 IN ('mail','email','gmail') THEN (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')
    WHEN ?3='matrix' THEN (c.source='matrix' OR c.source LIKE 'matrix:%')
    ELSE c.source=?3 END) AND (?4 IS NULL OR c.account_ref=?4 COLLATE BINARY)";
pub(super) const DISPLAY: &str =
    "COALESCE(NULLIF((SELECT name FROM contact_names x WHERE x.user_id=c.user_id
    AND x.source=c.source AND x.sender=c.sender AND x.is_explicit=1),''),
    NULLIF(trim(COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')),''),
    NULLIF('@'||p.username,'@'),NULLIF(p.phone,''),";
pub(super) const CONTACT_NAME:&str="(SELECT name FROM contact_names n WHERE n.user_id=c.user_id AND n.source=c.source AND n.sender=
    CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
    THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END))";

pub(super) fn permitted(opts: &McpSearchOptions, cid: &str) -> bool {
    !opts.ignored.contains(cid)
        && (opts.conversation_ids.is_empty() || opts.conversation_ids.iter().any(|id| id == cid))
}
fn conversation_lookup(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    opts: &McpSearchOptions,
) -> Result<Option<Value>, LiteralIdError> {
    use LiteralIdError::Unavailable;
    let Some(identity) = lookup_conversation_identity(db, owner, &opts.conversation_id)? else {
        return Ok(None);
    };
    if !permitted(opts, &identity.id) {
        return Ok(None);
    }
    let account = (!opts.account_ref.is_empty()).then_some(opts.account_ref.as_str());
    let sql=format!("SELECT c.id,c.source,c.sender,c.identity_id,c.account_ref,c.updated_at,m.message_id,m.body,m.received_at,
        {DISPLAY}{CONTACT_NAME} AS display_name
        FROM main.conversations c LEFT JOIN main.messages m ON m.rowid=(SELECT rowid FROM main.messages
        WHERE user_id=c.user_id AND conversation_id=c.id AND deleted_at IS NULL ORDER BY received_at DESC,rowid DESC LIMIT 1)
        LEFT JOIN main.search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id
        WHERE c.user_id=?1 COLLATE BINARY AND c.id=?2 COLLATE BINARY{SOURCE_SCOPE}");
    let row = db
        .query_row(
            &sql,
            params![owner.user_id(), identity.id, opts.source, account],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, f64>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<f64>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                ))
            },
        )
        .optional()?;
    let Some((
        id,
        source,
        sender,
        identity_id,
        account_ref,
        updated_at,
        mid,
        body,
        received_at,
        display_name,
    )) = row
    else {
        return Ok(None);
    };
    if id != identity.id
        || source != identity.source
        || account_ref != identity.account_ref
        || !updated_at.is_finite()
        || received_at.is_some_and(|v| !v.is_finite())
    {
        return Err(Unavailable);
    }
    let unread:i64=db.query_row("SELECT COUNT(*) FROM main.messages WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY AND seen_at IS NULL AND deleted_at IS NULL",
        params![owner.user_id(),id],|r|r.get(0))?;
    let body = body.unwrap_or_default();
    Ok(Some(
        json!({"id":id,"source":source,"sender":sender,"identity_id":identity_id,"display_name":display_name,
        "account_ref":account_ref,"preview":body.chars().take(300).collect::<String>(),"unread_count":unread,
        "last_at":received_at.filter(|v|*v!=0.0).unwrap_or(updated_at),"match_message_id":mid.unwrap_or_default(),
        "match_body":body.chars().take(500).collect::<String>(),"match_type":"exact","match_field":"id"}),
    ))
}
struct LiveMessage {
    id: String,
    body: String,
    at: f64,
    direction: String,
    thread: String,
    reply: String,
    cid: String,
    source: String,
    sender: String,
    account: String,
    peer: String,
    kind: String,
    username: String,
    display: String,
}
fn routing(metadata: &SearchRouting) -> Routing<'_> {
    Routing {
        author_id: &metadata.author_id,
        author_name: &metadata.author_name,
        author_username: &metadata.author_username,
        author_first_name: &metadata.author_first_name,
        author_last_name: &metadata.author_last_name,
        reply_to_message_id: &metadata.reply_to_message_id,
        reply_to_msg_id: &metadata.reply_to_msg_id,
        reply_to_top_id: &metadata.reply_to_top_id,
        thread_id: &metadata.thread_id,
        forum_topic: metadata.forum_topic,
        is_exact_account_mention: metadata.is_exact_account_mention,
        is_reply_to_account: metadata.is_reply_to_account,
    }
}
fn message_lookup(
    store: &ReadStore,
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    opts: &McpSearchOptions,
) -> Result<Option<Value>, LiteralIdError> {
    use LiteralIdError::{Ambiguous, Unavailable};
    let account = (!opts.account_ref.is_empty()).then_some(opts.account_ref.as_str());
    let sql=format!("SELECT m.message_id,m.body,m.received_at,m.direction,m.provider_thread_id,m.provider_reply_to,
        c.id,c.source,c.sender,c.account_ref,c.peer_id,c.conversation_kind,COALESCE(p.username,''),
        {DISPLAY}NULLIF(n.name,''),'') AS display_name
        FROM main.messages m JOIN main.conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
        LEFT JOIN main.search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id
        LEFT JOIN main.contact_names n ON n.user_id=c.user_id AND n.source=c.source AND n.sender=
          CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
          THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
        WHERE m.user_id=?1 COLLATE BINARY AND m.message_id=?2 COLLATE BINARY AND m.deleted_at IS NULL AND m.source=c.source
        {SOURCE_SCOPE} ORDER BY m.received_at DESC LIMIT 2");
    let mut stmt = db.prepare(&sql)?;
    let rows = stmt
        .query_map(
            params![owner.user_id(), opts.message_id, opts.source, account],
            |r| {
                Ok(LiveMessage {
                    id: r.get(0)?,
                    body: r.get(1)?,
                    at: r.get(2)?,
                    direction: r.get(3)?,
                    thread: r.get(4)?,
                    reply: r.get(5)?,
                    cid: r.get(6)?,
                    source: r.get(7)?,
                    sender: r.get(8)?,
                    account: r.get(9)?,
                    peer: r.get(10)?,
                    kind: r.get(11)?,
                    username: r.get(12)?,
                    display: r.get(13)?,
                })
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.len() > 1 {
        return Err(Ambiguous);
    }
    let Some(row) = rows.into_iter().next() else {
        return Ok(None);
    };
    if !permitted(opts, &row.cid) {
        return Ok(None);
    }
    if !row.at.is_finite() {
        return Err(Unavailable);
    }
    let keys = [SearchRoutingLocator {
        source: &row.source,
        message_id: &row.id,
    }];
    let metadata = store
        .search_routing_batch(owner, &keys)
        .map_err(|_| Unavailable)?;
    let [metadata] = metadata.as_slice() else {
        return Err(Unavailable);
    };
    let hit = prepare_and_project_search_hit(SearchHitRow {
        source: &row.source,
        account_ref: &row.account,
        conversation_id: &row.cid,
        message_id: &row.id,
        peer_id: &row.peer,
        conversation_kind: &row.kind,
        direction: &row.direction,
        sender: &row.sender,
        sender_name: "",
        display_name: &row.display,
        received_at: row.at,
        provider_thread_id: &row.thread,
        provider_reply_to: &row.reply,
        routing: routing(metadata),
        body: &row.body,
        match_type: "exact",
        score: 1.0,
        trusted_base_url: "https://msg.bezrabotnyi.com",
        peer_username: &row.username,
    })
    .map_err(|_| Unavailable)?;
    Ok(Some(hit))
}
pub(super) fn lookup_page(
    store: &ReadStore,
    owner: &AdmittedOwner<'_>,
    opts: &McpSearchOptions,
) -> Result<PrimaryExactPage, LiteralIdError> {
    use LiteralIdError::Unavailable;
    let snapshot = store.connection.unchecked_transaction()?;
    if !snapshot.is_readonly("main")?
        || !snapshot.query_row("PRAGMA query_only", [], |r| r.get::<_, bool>(0))?
    {
        return Err(Unavailable);
    }
    // Legacy conversation_id takes precedence if both identifiers are supplied.
    let (scope_name, result) = if !opts.conversation_id.is_empty() {
        ("conversation", conversation_lookup(&snapshot, owner, opts)?)
    } else if !opts.message_id.is_empty() {
        ("message", message_lookup(store, &snapshot, owner, opts)?)
    } else {
        return Err(Unavailable);
    };
    snapshot.commit()?;
    Ok(PrimaryExactPage {
        results: result.into_iter().collect(),
        offset: opts.offset,
        limit: opts.limit,
        scope: opts.conversation_ids.clone(),
        semantic_reason: "",
        scope_name,
        mode_used: "exact_id",
    })
}
