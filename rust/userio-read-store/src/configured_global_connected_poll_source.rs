//! Actual legacy global positional account scheduler. Each selected entry
//! remains a single opaque scope tied to the activated stage's retained
//! reader, and cannot grant HTTP auth or another account's writer identity.
use super::{
    configured_connected_poll_source::ConnectedPollCursor, ConnectedAccountScope,
    VerifiedConfiguredOwner,
};
use crate::ReadStore;
use std::{collections::BTreeSet, time::Duration};

const GLOBAL_QUERY: &str = "SELECT user_id,id,provider,can_read,enabled,credential_ref
    FROM main.provider_accounts WHERE enabled=1
      AND provider IN ('matrix','email','vk','max','yandex','dion')
      AND credential_ref LIKE 'connector:%'
    ORDER BY user_id,id LIMIT 10001";

#[derive(Eq, PartialEq)]
struct GlobalRow {
    scope: ConnectedAccountScope,
    can_read: bool,
}

fn observe(
    store: &ReadStore,
    anchor: &VerifiedConfiguredOwner<'_>,
) -> Result<Vec<GlobalRow>, &'static str> {
    anchor
        .current_identity(store)
        .map_err(|_| "global connected owner custody changed")?;
    let mut statement = store
        .connection
        .prepare(GLOBAL_QUERY)
        .map_err(|_| "global connected account selection unavailable")?;
    let mut rows = statement
        .query([])
        .map_err(|_| "global connected account selection unavailable")?;
    let mut selected = Vec::new();
    let mut seen = BTreeSet::new();
    while let Some(row) = rows
        .next()
        .map_err(|_| "global connected account selection unavailable")?
    {
        let user_id: String = row.get(0).map_err(|_| "invalid global connected scope")?;
        let account_id: String = row.get(1).map_err(|_| "invalid global connected scope")?;
        let provider: String = row.get(2).map_err(|_| "invalid global connected scope")?;
        let can_read: i64 = row.get(3).map_err(|_| "invalid global connected scope")?;
        let enabled: i64 = row.get(4).map_err(|_| "invalid global connected scope")?;
        let reference: String = row.get(5).map_err(|_| "invalid global connected scope")?;
        if selected.len() >= 10_000
            || user_id.is_empty()
            || account_id.is_empty()
            || user_id.chars().any(char::is_control)
            || account_id.chars().any(char::is_control)
            || reference.is_empty()
            || reference.chars().any(char::is_control)
            || !matches!(
                provider.as_str(),
                "matrix" | "email" | "vk" | "max" | "yandex" | "dion"
            )
            || enabled != 1
            || !matches!(can_read, 0 | 1)
            || !seen.insert((user_id.clone(), account_id.clone()))
        {
            return Err("invalid or oversized global connected scope");
        }
        selected.push(GlobalRow {
            scope: ConnectedAccountScope {
                user_id,
                account_id,
                provider,
                reference,
            },
            can_read: can_read == 1,
        });
    }
    drop(rows);
    drop(statement);
    anchor
        .current_identity(store)
        .map_err(|_| "global connected owner custody changed")?;
    Ok(selected)
}

pub(super) struct GlobalConnectedPollSource<'anchor, 'store> {
    store: &'store ReadStore,
    anchor: &'anchor VerifiedConfiguredOwner<'store>,
    rows: Vec<GlobalRow>,
}
impl<'anchor, 'store> GlobalConnectedPollSource<'anchor, 'store> {
    pub(super) fn observe(
        store: &'store ReadStore,
        anchor: &'anchor VerifiedConfiguredOwner<'store>,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            store,
            anchor,
            rows: observe(store, anchor)?,
        })
    }
    pub(super) fn recheck(&self) -> Result<(), &'static str> {
        if observe(self.store, self.anchor)? != self.rows {
            return Err("global connected account selection changed");
        }
        Ok(())
    }
    pub(super) fn next_batch<'a>(
        &'a self,
        cursor: &mut ConnectedPollCursor,
    ) -> Result<GlobalBatch<'a, 'anchor, 'store>, &'static str> {
        self.recheck()?;
        let batch = cursor.next(&self.rows);
        Ok(GlobalBatch {
            source: self,
            selected: batch.selected,
            wait: batch.wait_after_iteration,
        })
    }
}
pub(super) struct GlobalBatch<'a, 'anchor, 'store> {
    source: &'a GlobalConnectedPollSource<'anchor, 'store>,
    selected: Vec<&'a GlobalRow>,
    wait: Duration,
}
impl<'a, 'anchor, 'store> GlobalBatch<'a, 'anchor, 'store> {
    pub(super) fn len(&self) -> usize {
        self.selected.len()
    }
    pub(super) fn wait(&self) -> Duration {
        self.wait
    }
    pub(super) fn slot(
        &self,
        index: usize,
    ) -> Result<GlobalSelectedAccount<'a, 'anchor, 'store>, &'static str> {
        self.source.recheck()?;
        let row = self
            .selected
            .get(index)
            .copied()
            .ok_or("global connected slot unavailable")?;
        Ok(GlobalSelectedAccount {
            source: self.source,
            row,
        })
    }
}
pub(super) struct GlobalSelectedAccount<'a, 'anchor, 'store> {
    source: &'a GlobalConnectedPollSource<'anchor, 'store>,
    row: &'a GlobalRow,
}
impl GlobalSelectedAccount<'_, '_, '_> {
    pub(super) fn provider(&self) -> &str {
        &self.row.scope.provider
    }
    pub(super) fn can_read(&self) -> bool {
        self.row.can_read
    }
    pub(super) fn checked_scope(
        &self,
        store: &ReadStore,
        anchor: &VerifiedConfiguredOwner<'_>,
    ) -> Result<ConnectedAccountScope, &'static str> {
        if !self.row.can_read
            || !std::ptr::eq(store, self.source.store)
            || !std::ptr::eq(anchor, self.source.anchor)
        {
            return Err("global connected scope mismatch");
        }
        self.source.recheck()?;
        Ok(self.row.scope.clone())
    }
}
