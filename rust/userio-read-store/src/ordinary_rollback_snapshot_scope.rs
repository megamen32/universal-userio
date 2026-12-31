//! Same already admitted ordinary constructor transaction, rollback only.
//! A known legacy ALTER may initialize SQLite's empty internal TEMP schema.
//! Neither that shape alone nor the retained file scope grants this admission.
use rusqlite::{Connection, Transaction};
use std::{cell::Cell, marker::PhantomData, rc::Rc};

#[derive(Clone, Copy, Eq, PartialEq)]
enum SnapshotShape {
    Pristine,
    EmptyInternalTemp,
}

fn snapshot_shape(db: &Connection) -> rusqlite::Result<Option<SnapshotShape>> {
    if db.is_autocommit() {
        return Ok(None);
    }
    let has_temp = {
        let mut statement = db.prepare("PRAGMA database_list")?;
        let mut rows = statement.query([])?;
        let Some(main) = rows.next()? else {
            return Ok(None);
        };
        // The original anonymous-main restriction has not changed.
        if main.get::<_, String>(1)? != "main" || !main.get::<_, String>(2)?.is_empty() {
            return Ok(None);
        }
        if let Some(temp) = rows.next()? {
            if temp.get::<_, String>(1)? != "temp"
                || !temp.get::<_, String>(2)?.is_empty()
                || rows.next()?.is_some()
            {
                return Ok(None);
            }
            true
        } else {
            false
        }
    };
    if has_temp {
        if db.query_row("SELECT EXISTS(SELECT 1 FROM temp.sqlite_schema)", [], |r| {
            r.get::<_, bool>(0)
        })? {
            return Ok(None);
        }
        Ok(Some(SnapshotShape::EmptyInternalTemp))
    } else {
        Ok(Some(SnapshotShape::Pristine))
    }
}

// Only armed witnesses enter this slot.
std::thread_local! {
    static HELD: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Only the existing ordinary constructor owns this guard. It holds the
/// transaction with rollback drop behavior, not a path or caller-supplied ID.
pub(super) struct RollbackSnapshotScope {
    handle: usize,
    _local: PhantomData<Rc<()>>,
}

impl RollbackSnapshotScope {
    pub(super) fn begin(tx: &Transaction<'_>) -> Result<Self, super::OrdinaryBaseObservationError> {
        use super::OrdinaryBaseObservationError::NotIsolated;
        if snapshot_shape(tx)? != Some(SnapshotShape::Pristine) {
            return Err(NotIsolated);
        }
        let handle = unsafe { tx.handle() } as usize;
        // The unarmed witness changes no effect admission. Other pristine
        // anonymous constructors retain the ordinary strict path.
        Ok(Self {
            handle,
            _local: PhantomData,
        })
    }

    /// The caller must be the fixed legacy owner-rename or successful
    /// secretary-rebuild continuation, never an arbitrary TEMP observation.
    pub(super) fn after_known_rename(
        &self,
        tx: &Transaction<'_>,
    ) -> Result<(), super::OrdinaryBaseObservationError> {
        use super::OrdinaryBaseObservationError::NotIsolated;
        let handle = unsafe { tx.handle() } as usize;
        if handle != self.handle || snapshot_shape(tx)?.is_none() {
            return Err(NotIsolated);
        }
        HELD.with(|slot| {
            if slot.get().is_some_and(|held| held != self.handle) {
                return Err(NotIsolated);
            }
            slot.set(Some(self.handle));
            Ok(())
        })
    }
}
impl Drop for RollbackSnapshotScope {
    fn drop(&mut self) {
        HELD.with(|slot| {
            if slot.get() == Some(self.handle) {
                slot.set(None);
            }
        });
    }
}

/// Fixed schema effects may continue only on the exact held anonymous
/// transaction, after a known rename, and only while internal TEMP is empty.
/// No ordinary file, attached database, nonempty TEMP or commit is admitted.
pub(super) fn matches(db: &Connection) -> bool {
    HELD.with(|slot| {
        slot.get().is_some_and(|held| {
            held == unsafe { db.handle() } as usize
                && snapshot_shape(db).ok().flatten() == Some(SnapshotShape::EmptyInternalTemp)
        })
    })
}
