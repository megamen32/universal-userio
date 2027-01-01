//! Internal owner-list enrichment only, using the existing admitted scope.
//! No provider refresh, credential read, policy action, or authority creation.

use crate::{
    conversations::ConversationListRow,
    owner_read_router::{ConversationListEffects, ListEffectError, ListRowEnrichment},
    workspace_chat_policy::ReadCapabilityFact,
    AdmittedOwner, ReadStore,
};
use rusqlite::params_from_iter;
use std::collections::{HashMap, HashSet};

fn placeholder(text: &str) -> bool {
    text.starts_with('[') && text.ends_with(']')
}

fn last_text_bodies(
    store: &ReadStore,
    owner: &AdmittedOwner<'_>,
    ids: &[&str],
) -> Result<HashMap<String, String>, ListEffectError> {
    if ids.len() > 100 {
        return Err(ListEffectError);
    }
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    // Same existing window/order and deleted filter, for only the selected
    // canonical owner rows. Ties remain unspecified as in the Python query.
    let marks = vec!["?"; ids.len()].join(",");
    let query = format!(
        "SELECT conversation_id,body,received_at FROM (
         SELECT conversation_id,body,received_at,ROW_NUMBER() OVER (
            PARTITION BY conversation_id ORDER BY received_at DESC) AS rn
         FROM messages WHERE user_id=? AND conversation_id IN ({marks})
           AND deleted_at IS NULL
         ) WHERE rn<=30 ORDER BY conversation_id,received_at DESC"
    );
    let values = std::iter::once(owner.user_id()).chain(ids.iter().copied());
    let mut statement = store
        .connection
        .prepare(&query)
        .map_err(|_| ListEffectError)?;
    let rows = statement
        .query_map(params_from_iter(values), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|_| ListEffectError)?;
    let mut found = HashMap::new();
    for row in rows {
        let (id, body) = row.map_err(|_| ListEffectError)?;
        if !placeholder(&body) {
            // Exact setdefault semantics: even an empty first text wins.
            found.entry(id).or_insert(body);
        }
    }
    Ok(found)
}

/// Account completion remains the existing fail-closed default until composed
/// with the separate public account effect. The read fact must be supplied by
/// the same verified owner/list admission, never inferred from a stored row.
pub(crate) struct ScopedConversationListEffects<'a> {
    pub(crate) store: &'a ReadStore,
    pub(crate) read: ReadCapabilityFact,
}

impl ConversationListEffects for ScopedConversationListEffects<'_> {
    fn complete_list(
        &self,
        owner: &AdmittedOwner<'_>,
        rows: &[ConversationListRow],
    ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
        if self.read != ReadCapabilityFact::Enabled || rows.len() > 100 {
            return Err(ListEffectError);
        }
        let mut seen = HashSet::new();
        if rows
            .iter()
            .any(|row| row.id.is_empty() || !seen.insert(row.id.as_str()))
        {
            return Err(ListEffectError);
        }
        let ids: Vec<_> = rows
            .iter()
            .filter(|row| placeholder(row.preview.as_deref().unwrap_or("")))
            .map(|row| row.id.as_str())
            .collect();
        let mut text = last_text_bodies(self.store, owner, &ids)?;
        rows.iter()
            .map(|row| {
                let analysis_policy = self
                    .store
                    .workspace_policy_for_list_row(owner, row, self.read)
                    .map_err(|_| ListEffectError)?;
                Ok(ListRowEnrichment {
                    conversation_id: row.id.clone(),
                    placeholder_replacement: text.remove(row.id.as_str()),
                    analysis_policy,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{params, Connection};
    use serde_json::Value;

    fn fixture() -> ReadStore {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../tests/fixtures/workspace_chat_policy.sql"))
            .unwrap();
        db.execute_batch(include_str!("../tests/fixtures/owner_list_preview.sql"))
            .unwrap();
        for id in [
            "replace",
            "empty",
            "cutoff",
            "boundary",
            "whitespace",
            "ordinary",
            "missing",
        ] {
            db.execute(
                "INSERT INTO conversations VALUES (?,?,?,?,?,?,?,?)",
                params![
                    "fixture-owner",
                    id,
                    "telegram",
                    "account",
                    "peer",
                    "Fixture chat",
                    "direct",
                    12
                ],
            )
            .unwrap();
        }
        db.execute_batch("PRAGMA query_only=ON;").unwrap();
        ReadStore { connection: db }
    }

    fn row(id: &str, preview: &str) -> ConversationListRow {
        ConversationListRow {
            id: id.into(),
            source: "telegram".into(),
            sender: "Fixture chat".into(),
            identity_id: None,
            updated_at: 12.0,
            account_ref: "account".into(),
            peer_id: "peer".into(),
            preview: Some(preview.into()),
            last_at: None,
            unread_count: 0,
            unread_source: "local_mirror".into(),
            unread_observed_at: None,
            display_name: None,
            account_last_at: None,
        }
    }

    #[test]
    fn actual_list_combines_legacy_preview_and_workspace_policy() {
        let store = fixture();
        let scope = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let effects = ScopedConversationListEffects {
            store: &store,
            read: ReadCapabilityFact::Enabled,
        };
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/owner_list_preview.json"))
                .unwrap();
        let cases = cases.as_array().unwrap();
        let rows: Vec<_> = cases
            .iter()
            .map(|c| row(c["id"].as_str().unwrap(), c["preview"].as_str().unwrap()))
            .collect();
        let got = effects.complete_list(&scope, &rows).unwrap();
        for (case, item) in cases.iter().zip(got) {
            assert_eq!(item.conversation_id, case["id"].as_str().unwrap());
            assert_eq!(
                item.placeholder_replacement.as_deref(),
                case["replacement"].as_str()
            );
            assert_eq!(item.analysis_policy["conversation_id"], case["id"]);
            assert_eq!(item.analysis_policy["allowed"], true);
            assert_eq!(item.analysis_policy["policy_revision"], 0);
        }
    }

    #[test]
    fn missing_scope_or_read_fact_refuses_entire_list() {
        let store = fixture();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let effects = ScopedConversationListEffects {
            store: &store,
            read: ReadCapabilityFact::Enabled,
        };
        let foreign = AdmittedOwner::from_admission("foreign-owner").unwrap();
        assert!(effects
            .complete_list(&foreign, &[row("replace", "[image]")])
            .is_err());
        assert!(effects
            .complete_list(
                &owner,
                &[row("replace", "[image]"), row("absent", "[file]")]
            )
            .is_err());
        for read in [ReadCapabilityFact::Disabled, ReadCapabilityFact::Unverified] {
            let denied = ScopedConversationListEffects {
                store: &store,
                read,
            };
            assert!(denied
                .complete_list(&owner, &[row("replace", "[image]")])
                .is_err());
        }
        let no_schema = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let missing = ScopedConversationListEffects {
            store: &no_schema,
            read: ReadCapabilityFact::Enabled,
        };
        assert!(missing
            .complete_list(&owner, &[row("replace", "[image]")])
            .is_err());
    }
}
