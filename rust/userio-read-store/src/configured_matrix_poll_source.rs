//! Same retained configured owner, exact registered Matrix polling source.
//! No public account/ref/cursor getter, provider or grant. Other owners and
//! legacy noncanonical connection ids are not inferred.
use super::VerifiedConfiguredOwner;
use crate::ReadStore;
use rusqlite::params;
use std::collections::BTreeSet;

const MATRIX_POLL_QUERY: &str = "
    SELECT a.user_id,a.id,a.provider,a.display_name,a.can_read,a.enabled,a.credential_ref,
           p.user_id,p.key,p.value
    FROM main.provider_accounts a
    LEFT JOIN main.user_preferences p ON p.user_id=a.user_id COLLATE BINARY
         AND p.key=('source_cursor:'||a.id) COLLATE BINARY
    WHERE a.user_id=?1 COLLATE BINARY AND a.provider='matrix' COLLATE BINARY
      AND a.enabled=1 AND typeof(a.credential_ref)='text'
      AND a.credential_ref LIKE 'connector:%'
    ORDER BY a.id COLLATE BINARY LIMIT 10001";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MatrixPollSourceError {
    OwnerUnavailable,
    ReadUnavailable,
    StoreUnavailable,
    Incompatible,
    Changed,
    MissingBinding,
}
#[derive(Eq, PartialEq)]
struct OpaqueConnectorRef(String);
impl OpaqueConnectorRef {
    fn parse(value: String) -> Result<Self, MatrixPollSourceError> {
        let key = value
            .strip_prefix("connector:")
            .ok_or(MatrixPollSourceError::Incompatible)?;
        // Exact legacy ConnectorSecrets._ID_RE, no path input.
        if !(24..=64).contains(&key.len())
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        {
            return Err(MatrixPollSourceError::Incompatible);
        }
        Ok(Self(value))
    }
}
#[derive(Eq, PartialEq)]
struct MatrixPollRow {
    owner: String,
    account_id: String,
    own_user: String,
    reference: OpaqueConnectorRef,
    cursor: Option<String>,
}
fn canonical_account_id(id: &str) -> bool {
    id.strip_prefix("matrix:").is_some_and(|s| {
        s.len() == 28
            && s.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}
fn observe_rows<'s>(
    store: &'s ReadStore,
    owner: &VerifiedConfiguredOwner<'s>,
) -> Result<Vec<MatrixPollRow>, MatrixPollSourceError> {
    use MatrixPollSourceError::*;
    let identity = owner
        .current_identity(store)
        .map_err(|_| OwnerUnavailable)?;
    let query_only: bool = store
        .connection
        .query_row("PRAGMA query_only", [], |row| row.get(0))
        .map_err(|_| StoreUnavailable)?;
    if !query_only
        && !store
            .connection
            .is_readonly("main")
            .map_err(|_| StoreUnavailable)?
    {
        return Err(StoreUnavailable);
    }

    let capabilities = store
        .observe_configured_capabilities(owner)
        .map_err(|_| ReadUnavailable)?;
    if !capabilities
        .current_values()
        .map_err(|_| ReadUnavailable)?
        .read()
    {
        return Err(ReadUnavailable);
    }
    let mut statement = store
        .connection
        .prepare(MATRIX_POLL_QUERY)
        .map_err(|_| StoreUnavailable)?;
    let mut rows = statement
        .query(params![identity.user_id()])
        .map_err(|_| StoreUnavailable)?;
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    while let Some(row) = rows.next().map_err(|_| StoreUnavailable)? {
        let uid: String = row.get(0).map_err(|_| Incompatible)?;
        let account_id: String = row.get(1).map_err(|_| Incompatible)?;
        let provider: String = row.get(2).map_err(|_| Incompatible)?;
        let own_user: String = row.get(3).map_err(|_| Incompatible)?;
        let read: i64 = row.get(4).map_err(|_| Incompatible)?;
        let enabled: i64 = row.get(5).map_err(|_| Incompatible)?;
        let reference = OpaqueConnectorRef::parse(row.get(6).map_err(|_| Incompatible)?)?;
        let cursor_owner: Option<String> = row.get(7).map_err(|_| Incompatible)?;
        let cursor_key: Option<String> = row.get(8).map_err(|_| Incompatible)?;
        let cursor: Option<String> = row.get(9).map_err(|_| Incompatible)?;
        if result.len() >= 10_000
            || uid != identity.user_id()
            || provider != "matrix"
            || read != 1
            || enabled != 1
            || !canonical_account_id(&account_id)
            || own_user.is_empty()
            || !seen.insert(account_id.clone())
        {
            return Err(Incompatible);
        }
        match (&cursor_owner, &cursor_key, &cursor) {
            (None, None, None) => {}
            (Some(cursor_owner), Some(cursor_key), Some(_))
                if cursor_owner == &uid && cursor_key == &format!("source_cursor:{account_id}") => {
            }
            _ => return Err(Incompatible),
        }
        result.push(MatrixPollRow {
            owner: uid,
            account_id,
            own_user,
            reference,
            cursor,
        });
    }
    drop(rows);
    drop(statement);
    owner
        .current_identity(store)
        .map_err(|_| OwnerUnavailable)?;
    if !capabilities
        .current_values()
        .map_err(|_| ReadUnavailable)?
        .read()
    {
        return Err(ReadUnavailable);
    }
    Ok(result)
}
pub(crate) struct ConfiguredMatrixPollSource<'a, 's> {
    store: &'s ReadStore,
    owner: &'a VerifiedConfiguredOwner<'s>,
    rows: Vec<MatrixPollRow>,
}
impl<'s> VerifiedConfiguredOwner<'s> {
    pub(crate) fn observe_configured_matrix_poll_sources<'a>(
        &'a self,
        store: &'s ReadStore,
    ) -> Result<ConfiguredMatrixPollSource<'a, 's>, MatrixPollSourceError> {
        let rows = observe_rows(store, self)?;
        Ok(ConfiguredMatrixPollSource {
            store,
            owner: self,
            rows,
        })
    }
}
impl ConfiguredMatrixPollSource<'_, '_> {
    pub(crate) fn recheck(&self) -> Result<(), MatrixPollSourceError> {
        if observe_rows(self.store, self.owner)? != self.rows {
            return Err(MatrixPollSourceError::Changed);
        }
        Ok(())
    }

    // The only permitted mutation for a consumed selected page is its
    // exact cursor readback. Every other retained row/field remains equal.
    fn recheck_selected_cursor(
        &self,
        selected: &MatrixPollRow,
        expected: Option<&str>,
    ) -> Result<(), MatrixPollSourceError> {
        let current = observe_rows(self.store, self.owner)?;
        if current.len() != self.rows.len() {
            return Err(MatrixPollSourceError::Changed);
        }
        let mut matched = false;
        for (old, new) in self.rows.iter().zip(current.iter()) {
            if std::ptr::eq(old, selected) {
                matched = true;
                if old.owner != new.owner
                    || old.account_id != new.account_id
                    || old.own_user != new.own_user
                    || old.reference != new.reference
                    || new.cursor.as_deref() != expected
                {
                    return Err(MatrixPollSourceError::Changed);
                }
            } else if old != new {
                return Err(MatrixPollSourceError::Changed);
            }
        }
        if !matched {
            return Err(MatrixPollSourceError::MissingBinding);
        }
        Ok(())
    }
}
/// Selected owner-local scheduling slot matched to the actual retained Matrix
/// source. No credential read or provider permission.
pub(crate) struct RetainedMatrixPollSlot<'a, 'owner, 'store, 'p, 'po, 'ps> {
    source: &'a ConfiguredMatrixPollSource<'owner, 'store>,
    row: &'a MatrixPollRow,
    selected: super::configured_connected_poll_source::SelectedMatrixSlot<'p, 'po, 'ps>,
}
impl<'owner, 'store> ConfiguredMatrixPollSource<'owner, 'store> {
    pub(crate) fn retain_selected_matrix_slot<'a, 'p, 'po, 'ps>(
        &'a self,
        selected: super::configured_connected_poll_source::SelectedMatrixSlot<'p, 'po, 'ps>,
    ) -> Result<RetainedMatrixPollSlot<'a, 'owner, 'store, 'p, 'po, 'ps>, MatrixPollSourceError>
    {
        self.recheck()?;
        selected
            .recheck_scope(self.store, self.owner)
            .map_err(|_| MatrixPollSourceError::MissingBinding)?;
        let row = self
            .rows
            .iter()
            .find(|row| selected.matches_account(&row.account_id))
            .ok_or(MatrixPollSourceError::MissingBinding)?;
        let bound = RetainedMatrixPollSlot {
            source: self,
            row,
            selected,
        };
        bound.recheck()?;
        Ok(bound)
    }
}
impl RetainedMatrixPollSlot<'_, '_, '_, '_, '_, '_> {
    pub(crate) fn recheck(&self) -> Result<(), MatrixPollSourceError> {
        self.recheck_expected_cursor(self.row.cursor.as_deref())
    }
    fn recheck_expected_cursor(&self, expected: Option<&str>) -> Result<(), MatrixPollSourceError> {
        self.source.recheck_selected_cursor(self.row, expected)?;
        self.selected
            .recheck_scope(self.source.store, self.source.owner)
            .map_err(|_| MatrixPollSourceError::MissingBinding)?;
        if !self.selected.matches_account(&self.row.account_id) {
            return Err(MatrixPollSourceError::MissingBinding);
        }
        Ok(())
    }
}

#[cfg(all(target_os = "linux", feature = "matrix-native-provider-config"))]
#[path = "configured_matrix_vault_source.rs"]
mod vault_source;

#[cfg(test)]
#[path = "configured_matrix_poll_source_tests.rs"]
mod tests;

#[cfg(all(target_os = "linux", feature = "matrix-native-provider-config"))]
pub(crate) use vault_source::run_selected_matrix_slot;
