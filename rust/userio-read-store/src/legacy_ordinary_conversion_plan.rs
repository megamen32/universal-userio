//! Recognize only proven pre-user legacy ordinary table lineages and describe
//! the fixed legacy owner-parameter copy projections. No SQL executor, owner
//! value, credential-bearing source, or effect authority is exposed.
//! This is an incomplete plan, never the _migrate_legacy transition itself.

const CONVERSATIONS_TARGET: &str =
    "id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at";
const MESSAGES_TARGET: &str = "source,message_id,conversation_id,sender,body,received_at,seen_at";
const DRAFTS_TARGET: &str = "id,conversation_id,body,status,created_at,approved_at,outbox_receipt";
const IDENTITIES_TARGET: &str = "source,external_id,identity_id,display_name";
const REPLY_RULES_TARGET: &str = "identity_id,source,route_id,response_mode";

// Proven historical CREATEs: initial b9c6404db702b19a9dc86ead59fa06966b2df2fa,
// pre-multi-user d017228f9045dff18a4527a419a8cc5dd6b6d060, plus the exact
// documented ADD COLUMN variants and current test_multi_user legacy fixture.
const CONVERSATIONS_INITIAL: &str = "( id TEXT PRIMARY KEY, conversation_key TEXT UNIQUE NOT NULL, route_id TEXT NOT NULL, source TEXT NOT NULL, sender TEXT NOT NULL, updated_at REAL NOT NULL )";
const CONVERSATIONS_FRESH: &str = "( id TEXT PRIMARY KEY, conversation_key TEXT UNIQUE NOT NULL, route_id TEXT NOT NULL, source TEXT NOT NULL, sender TEXT NOT NULL, identity_id TEXT, response_mode TEXT NOT NULL DEFAULT 'approve', updated_at REAL NOT NULL )";
const CONVERSATIONS_FIXTURE: &str = "( id TEXT PRIMARY KEY, conversation_key TEXT UNIQUE NOT NULL, route_id TEXT NOT NULL, source TEXT NOT NULL, sender TEXT NOT NULL, identity_id TEXT, response_mode TEXT NOT NULL, updated_at REAL NOT NULL )";
const MESSAGES_INITIAL: &str = "( source TEXT NOT NULL, message_id TEXT NOT NULL, conversation_id TEXT NOT NULL, sender TEXT NOT NULL, body TEXT NOT NULL, received_at REAL NOT NULL, PRIMARY KEY(source, message_id) )";
const MESSAGES_FRESH: &str = "( source TEXT NOT NULL, message_id TEXT NOT NULL, conversation_id TEXT NOT NULL, sender TEXT NOT NULL, body TEXT NOT NULL, received_at REAL NOT NULL, seen_at REAL, PRIMARY KEY(source, message_id) )";
const DRAFTS_SHAPE: &str = "( id TEXT PRIMARY KEY, conversation_id TEXT NOT NULL, body TEXT NOT NULL, status TEXT NOT NULL, created_at REAL NOT NULL, approved_at REAL, outbox_receipt TEXT )";
const IDENTITIES_SHAPE: &str = "( source TEXT NOT NULL, external_id TEXT NOT NULL, identity_id TEXT NOT NULL, display_name TEXT NOT NULL, PRIMARY KEY(source, external_id) )";
const REPLY_RULES_SHAPE: &str = "( identity_id TEXT NOT NULL, source TEXT NOT NULL, route_id TEXT NOT NULL, response_mode TEXT NOT NULL, PRIMARY KEY(identity_id, source) )";
const CONVERSATIONS_IDENTITY_ADDITIVE: &str = "( id TEXT PRIMARY KEY, conversation_key TEXT UNIQUE NOT NULL, route_id TEXT NOT NULL, source TEXT NOT NULL, sender TEXT NOT NULL, updated_at REAL NOT NULL , identity_id TEXT)";
const CONVERSATIONS_BOTH_ADDITIVE: &str = "( id TEXT PRIMARY KEY, conversation_key TEXT UNIQUE NOT NULL, route_id TEXT NOT NULL, source TEXT NOT NULL, sender TEXT NOT NULL, updated_at REAL NOT NULL , identity_id TEXT, response_mode TEXT NOT NULL DEFAULT 'approve')";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LegacyTable {
    Conversations,
    Messages,
    Drafts,
    Identities,
    ReplyRules,
}
const ORDER: &[LegacyTable] = &[
    LegacyTable::Conversations,
    LegacyTable::Messages,
    LegacyTable::Drafts,
    LegacyTable::Identities,
    LegacyTable::ReplyRules,
];

impl LegacyTable {
    fn names(self) -> (&'static str, &'static str) {
        use LegacyTable::*;
        match self {
            Conversations => ("conversations", "legacy_conversations"),
            Messages => ("messages", "legacy_messages"),
            Drafts => ("drafts", "legacy_drafts"),
            Identities => ("identities", "legacy_identities"),
            ReplyRules => ("reply_rules", "legacy_reply_rules"),
        }
    }

    fn columns(self) -> &'static str {
        use LegacyTable::*;
        match self {
            Conversations => CONVERSATIONS_TARGET,
            Messages => MESSAGES_TARGET,
            Drafts => DRAFTS_TARGET,
            Identities => IDENTITIES_TARGET,
            ReplyRules => REPLY_RULES_TARGET,
        }
    }

    fn variants(self) -> &'static [(&'static str, &'static str)] {
        use LegacyTable::*;
        match self {
            Conversations => &[
                (
                    CONVERSATIONS_INITIAL,
                    "id,conversation_key,route_id,source,sender,NULL,'approve',updated_at",
                ),
                (
                    CONVERSATIONS_IDENTITY_ADDITIVE,
                    "id,conversation_key,route_id,source,sender,identity_id,'approve',updated_at",
                ),
                (CONVERSATIONS_BOTH_ADDITIVE, CONVERSATIONS_TARGET),
                (CONVERSATIONS_FRESH, CONVERSATIONS_TARGET),
                (CONVERSATIONS_FIXTURE, CONVERSATIONS_TARGET),
            ],
            Messages => &[
                (
                    MESSAGES_INITIAL,
                    "source,message_id,conversation_id,sender,body,received_at,NULL",
                ),
                (MESSAGES_FRESH, MESSAGES_TARGET),
            ],
            Drafts => &[(DRAFTS_SHAPE, DRAFTS_TARGET)],
            Identities => &[(IDENTITIES_SHAPE, IDENTITIES_TARGET)],
            ReplyRules => &[(REPLY_RULES_SHAPE, REPLY_RULES_TARGET)],
        }
    }
}

/// Nonsecret, previously observed catalogue facts only, not a custody proof.
/// Any extra index, trigger or referencing object must be independently
/// resolved before planning this old shape. No row values are accepted.
pub(crate) struct OldTableMetadata<'a> {
    pub(crate) name: &'a str,
    pub(crate) create_sql: &'a str,
    pub(crate) has_extra_dependencies: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LegacyPlanError {
    MissingLegacyConversation,
    UnknownTable,
    MixedOrDuplicateTable(LegacyTable),
    UnsupportedShape(LegacyTable),
    ExtraDependencies(LegacyTable),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CopyProjection {
    pub(crate) table: LegacyTable,
    pub(crate) target_columns: &'static str,
    pub(crate) select_columns: &'static str,
    // Legacy owner parameter is intentionally not a value or bindable token.
    pub(crate) requires_verified_owner_parameter: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LegacyStep {
    RenameToLegacy(LegacyTable),
    StageCurrentDataBase,
    ProposeOwnerBoundCopy(CopyProjection),
    DropOnlyAfterLosslessProof(LegacyTable),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LegacyBlocker {
    VerifiedWritableOwnerMissing,
    CompleteCatalogueProofMissing,
    LosslessCopyAndDropProofMissing,
    CredentialBearingProviderAccountsExcluded,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct UncommittableLegacyPlan {
    pub(crate) steps: Vec<LegacyStep>,
    pub(crate) blockers: Vec<LegacyBlocker>,
}

// Token boundaries and exact quoted content are retained. SQL cannot be
// executed from these facts. Comments, unknown constraints, extra fields,
// and alternate quoted identifiers are not accepted as known old shapes.
fn tokens(sql: &str) -> Vec<String> {
    let mut chars = sql.chars().peekable();
    let mut out = Vec::new();
    while let Some(c) = chars.next() {
        if c.is_ascii_whitespace() {
            continue;
        }
        let mut token = String::from(c);
        if c == '\'' || c == '"' {
            while let Some(n) = chars.next() {
                token.push(n);
                if n == c {
                    break;
                }
            }
        } else if c.is_ascii_alphanumeric() || c == '_' {
            while chars
                .peek()
                .is_some_and(|n| n.is_ascii_alphanumeric() || *n == '_')
            {
                token.push(chars.next().expect("peeked token"));
            }
            token.make_ascii_lowercase();
        }
        out.push(token);
    }
    if out.last().is_some_and(|token| token == ";") {
        out.pop();
    }
    out
}

fn recognize(
    table: LegacyTable,
    metadata: &OldTableMetadata<'_>,
) -> Result<CopyProjection, LegacyPlanError> {
    if metadata.has_extra_dependencies {
        return Err(LegacyPlanError::ExtraDependencies(table));
    }
    let sql = tokens(metadata.create_sql);
    let quoted = format!("\"{}\"", metadata.name);
    if sql.len() < 4
        || sql[0] != "create"
        || sql[1] != "table"
        || (sql[2] != metadata.name && sql[2] != quoted)
    {
        return Err(LegacyPlanError::UnsupportedShape(table));
    }
    let select_columns = table
        .variants()
        .iter()
        .find_map(|&(body, select)| (sql[3..] == tokens(body)).then_some(select))
        .ok_or(LegacyPlanError::UnsupportedShape(table))?;
    Ok(CopyProjection {
        table,
        target_columns: table.columns(),
        select_columns,
        requires_verified_owner_parameter: true,
    })
}

/// Recognize the known old conversations trigger or its already-renamed
/// counterpart, then describe exactly the ordinary relative rename/base/
/// copy/drop sequence. Mixed old/current targets (interrupted conversion)
/// are refused until exact lossless recovery is proven. Provider table
/// presence alone is a blocker; its shape and data are outside this module.
pub(crate) fn plan_legacy_ordinary_conversion(
    catalogue: &[OldTableMetadata<'_>],
    credential_bearing_provider_table_present: bool,
) -> Result<UncommittableLegacyPlan, LegacyPlanError> {
    use LegacyBlocker::*;
    use LegacyStep::*;
    if catalogue.iter().any(|entry| {
        !ORDER.iter().any(|table| {
            let (old, renamed) = table.names();
            entry.name == old || entry.name == renamed
        })
    }) {
        return Err(LegacyPlanError::UnknownTable);
    }
    let mut steps = Vec::new();
    let mut copies = Vec::new();
    for &table in ORDER {
        let (old, renamed) = table.names();
        let mut found = catalogue
            .iter()
            .filter(|entry| entry.name == old || entry.name == renamed);
        let Some(entry) = found.next() else {
            if table == LegacyTable::Conversations {
                return Err(LegacyPlanError::MissingLegacyConversation);
            }
            continue;
        };
        if found.next().is_some() {
            return Err(LegacyPlanError::MixedOrDuplicateTable(table));
        }
        let copy = recognize(table, entry)?;
        if entry.name == old {
            steps.push(RenameToLegacy(table));
        }
        copies.push(copy);
    }
    steps.push(StageCurrentDataBase);
    for copy in copies {
        steps.push(ProposeOwnerBoundCopy(copy));
        // Legacy INSERT OR IGNORE may lose conflicting rows. This descriptive
        // plan never permits the subsequent DROP without independent proof.
        steps.push(DropOnlyAfterLosslessProof(copy.table));
    }
    let mut blockers = vec![
        VerifiedWritableOwnerMissing,
        CompleteCatalogueProofMissing,
        LosslessCopyAndDropProofMissing,
    ];
    if credential_bearing_provider_table_present {
        blockers.push(CredentialBearingProviderAccountsExcluded);
    }
    Ok(UncommittableLegacyPlan { steps, blockers })
}

#[cfg(test)]
#[path = "legacy_ordinary_conversion_plan_tests.rs"]
mod tests;

// Unactivated fixed SQL templates; private until a verified writer-owner exists.
#[path = "legacy_fixed_conversion_sql.rs"]
pub(crate) mod legacy_fixed_conversion_sql;
