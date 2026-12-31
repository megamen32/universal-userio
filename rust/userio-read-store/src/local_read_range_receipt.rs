//! Coherent same-transaction observation/readback for the existing local
//! range effect; no message bodies, provider actions, or authority issuance.
use super::LocalReadError;
use rusqlite::{params, Connection, Row};

#[derive(PartialEq)]
struct RangeRow {
    rowid: i64,
    source: String,
    message_id: String,
    received_at: f64,
    direction: String,
    seen_at: Option<f64>,
    provider_read: Option<i64>,
}

fn read_row(row: &Row<'_>) -> rusqlite::Result<RangeRow> {
    Ok(RangeRow {
        rowid: row.get(0)?,
        source: row.get(1)?,
        message_id: row.get(2)?,
        received_at: row.get(3)?,
        direction: row.get(4)?,
        seen_at: row.get(5)?,
        provider_read: row.get(6)?,
    })
}

pub(super) struct RangeReceipt(Vec<RangeRow>);

impl RangeReceipt {
    /// Capture only the eligible temporal range under the immediate
    /// transaction. Existing seen timestamps and remote read flags are
    /// retained for exact comparison, not interpreted as provider ACKs.
    pub(super) fn capture(
        connection: &Connection,
        owner: &str,
        chat: &str,
        received_at: f64,
        rowid: i64,
    ) -> Result<Self, LocalReadError> {
        let mut statement = connection.prepare(include_str!("local_read_range_observe.sql"))?;
        let mut rows = statement.query(params![owner, chat, received_at, rowid])?;
        let mut snapshot = Vec::new();
        while let Some(row) = rows.next()? {
            let item = read_row(row)?;
            if !item.received_at.is_finite() || item.seen_at.is_some_and(|stamp| !stamp.is_finite())
            {
                return Err(LocalReadError::UnexpectedReadback);
            }
            // Preserve the existing local-only refusal: never mark an
            // anomalous unseen Telegram row without a provider ACK path.
            if item.source == "telegram" && item.seen_at.is_none() {
                return Err(LocalReadError::InvalidScope);
            }
            snapshot.push(item);
        }
        Ok(Self(snapshot))
    }

    /// Stream the post-update range in the same rowid order. Exactly the
    /// previously unseen rows may acquire the timestamp; missing/extra/
    /// changed rows, changed remote flags, or an unexpected count refuse.
    /// No second full range allocation or affected-row-count-only success.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn verify(
        self,
        connection: &Connection,
        owner: &str,
        chat: &str,
        received_at: f64,
        rowid: i64,
        seen_at: f64,
        changed: usize,
    ) -> Result<(), LocalReadError> {
        let pending = self.0.iter().filter(|row| row.seen_at.is_none()).count();
        if pending != changed {
            return Err(LocalReadError::UnexpectedReadback);
        }
        let mut statement = connection.prepare(include_str!("local_read_range_observe.sql"))?;
        let mut rows = statement.query(params![owner, chat, received_at, rowid])?;
        for mut expected in self.0 {
            if expected.seen_at.is_none() {
                expected.seen_at = Some(seen_at);
            }
            let actual = rows.next()?.ok_or(LocalReadError::UnexpectedReadback)?;
            if read_row(actual)? != expected {
                return Err(LocalReadError::UnexpectedReadback);
            }
        }
        if rows.next()?.is_some() {
            return Err(LocalReadError::UnexpectedReadback);
        }
        Ok(())
    }
}
