//! Actual legacy conversation-collapsed typo pass. Same retained snapshot;
//! no second SQLite file descriptor and no shared progress callback.
use super::{ConversationSearchError as Error, ConversationSearchOptions, Hit};
use crate::AdmittedOwner;
use rusqlite::{params, Connection, Transaction};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc::{self, Sender},
    thread::JoinHandle,
    time::{Duration, Instant},
};
use userio_core::{search_distance::fuzzy_score, search_normalized_terms::PreparedSearchTerms};

pub(crate) struct Deadline<'a> {
    db: &'a Connection,
    old_busy: u64,
    stop: Option<Sender<()>>,
    timer: Option<JoinHandle<()>>,
    deadline: Instant,
    restored: bool,
}
impl<'a> Deadline<'a> {
    pub(crate) fn start(db: &'a Connection, budget: Duration) -> Result<Self, Error> {
        // This is the single-thread-selected read connection (rusqlite
        // Connection is !Sync). A one-shot interrupt handle is independent
        // of connection callbacks and the timer is joined before returning.
        // Match the dedicated fuzzy reader's no-busy-wait policy only for
        // this request, then restore and verify the exact original value.
        let old: i64 = db.query_row("PRAGMA busy_timeout", [], |r| r.get(0))?;
        let old_busy = u64::try_from(old).map_err(|_| Error::Unavailable)?;
        let deadline = Instant::now() + budget;
        db.busy_timeout(Duration::ZERO)?;
        let mut guard = Self {
            db,
            old_busy,
            stop: None,
            timer: None,
            deadline,
            restored: false,
        };
        let (stop, recv) = mpsc::channel();
        let interrupt = db.get_interrupt_handle();
        guard.stop = Some(stop);
        guard.timer = Some(
            std::thread::Builder::new()
                .name("userio-fuzzy-deadline".into())
                .spawn(move || {
                    if matches!(
                        recv.recv_timeout(deadline.saturating_duration_since(Instant::now())),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        // A timeout may happen just before a SQL statement
                        // starts. Repeat only until this request's stop token;
                        // restoration joins us before any unrelated query.
                        loop {
                            interrupt.interrupt();
                            if !matches!(
                                recv.recv_timeout(Duration::from_millis(5)),
                                Err(mpsc::RecvTimeoutError::Timeout)
                            ) {
                                break;
                            }
                        }
                    }
                })
                .map_err(|_| Error::Unavailable)?,
        );
        if db.query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0))? != 0 {
            return Err(Error::Unavailable);
        }
        Ok(guard)
    }
    pub(crate) fn check(&self) -> Result<(), Error> {
        if Instant::now() >= self.deadline {
            Err(Error::Unavailable)
        } else {
            Ok(())
        }
    }
    fn restore(&mut self) -> Result<(), Error> {
        if self.restored {
            return Ok(());
        }
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let joined = self
            .timer
            .take()
            .map(|timer| timer.join().is_ok())
            .unwrap_or(true);
        self.db.busy_timeout(Duration::from_millis(self.old_busy))?;
        self.restored = true;
        if !joined
            || self
                .db
                .query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0))?
                != self.old_busy as i64
        {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
    pub(crate) fn finish<T>(mut self, result: Result<T, Error>) -> Result<T, Error> {
        let within = self.check();
        self.restore()?;
        within?;
        result
    }
}
impl Drop for Deadline<'_> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

const SCOPE:&str="d.user_id=?1 AND c.user_id=?1
 AND NOT EXISTS(SELECT 1 FROM phone_conversation_aliases pa WHERE pa.user_id=c.user_id AND pa.old_id=c.id)
 AND (?2 IS NULL OR CASE WHEN ?2 IN ('mail','email','gmail') THEN
 (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')
 WHEN ?2='matrix' THEN (c.source='matrix' OR c.source LIKE 'matrix:%') ELSE c.source=?2 END)
 AND (?3 IS NULL OR c.account_ref=?3)";
const TEXT_ROWS:&str="SELECT d.id,d.conversation_id,d.kind,d.text,m.received_at,c.updated_at
 FROM search_documents d JOIN conversations c ON c.user_id=d.user_id AND c.id=d.conversation_id
 LEFT JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=c.user_id AND m.conversation_id=c.id AND m.source=c.source AND m.deleted_at IS NULL
 WHERE ((d.kind='contact' AND d.message_rowid IS NULL) OR (d.kind='message' AND m.rowid IS NOT NULL)) AND ";
struct Ranked {
    doc: i64,
    score: usize,
    contact: bool,
    time: f64,
}
impl Ranked {
    fn compare(&self, other: &Self) -> std::cmp::Ordering {
        self.score
            .cmp(&other.score)
            .then(other.contact.cmp(&self.contact))
            .then_with(|| {
                other
                    .time
                    .partial_cmp(&self.time)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    }
}
struct Ranker<'a> {
    tokens: &'a [&'a str],
    skip: &'a BTreeSet<String>,
    positions: BTreeMap<String, usize>,
    found: Vec<Ranked>,
}
impl Ranker<'_> {
    fn page(
        &mut self,
        mut rows: rusqlite::Rows<'_>,
        deadline: &Deadline<'_>,
    ) -> Result<(usize, i64), Error> {
        let mut n = 0;
        let mut last = i64::MAX;
        while let Some(row) = rows.next()? {
            if n % 50 == 0 {
                deadline.check()?;
            }
            n += 1;
            let doc: i64 = row.get(0)?;
            last = doc;
            let id: String = row.get(1)?;
            if self.skip.contains(&id) {
                continue;
            }
            let kind: String = row.get(2)?;
            let contact = match kind.as_str() {
                "contact" => true,
                "message" => false,
                _ => return Err(Error::Unavailable),
            };
            let text: String = row.get(3)?;
            // Current shared kernel bounds candidate memory; never silently
            // skip an overlarge potentially matching conversation.
            if text.len() > 128 * 1024 {
                return Err(Error::Unavailable);
            }
            let received: Option<f64> = row.get(4)?;
            let updated: f64 = row.get(5)?;
            let time = received.filter(|v| *v != 0.).unwrap_or(updated);
            if !time.is_finite() {
                return Err(Error::Unavailable);
            }
            let exact: Vec<_> = self
                .tokens
                .iter()
                .map(|token| text.contains(*token))
                .collect();
            let words: Vec<_> = text.split_whitespace().collect();
            let Some(score) = fuzzy_score(self.tokens, &exact, &words) else {
                continue;
            };
            let rank = Ranked {
                doc,
                score,
                contact,
                time,
            };
            if let Some(&pos) = self.positions.get(&id) {
                if rank.compare(&self.found[pos]).is_lt() {
                    self.found[pos] = rank;
                }
            } else {
                self.positions.insert(id, self.found.len());
                self.found.push(rank);
            }
        }
        deadline.check()?;
        Ok((n, last))
    }
}
fn exact_skip(
    snapshot: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    options: &ConversationSearchOptions<'_>,
    terms: &PreparedSearchTerms<'_>,
    tokens: &str,
    attachments: bool,
) -> Result<BTreeSet<String>, Error> {
    // Same exact candidate CTE as the chat page, but no contact/body
    // presentation for the up-to-100000 legacy exact exclusion set.
    let prefix = include_str!("conversation_search_exact.sql")
        .split_once("), ranked AS (")
        .ok_or(Error::Unavailable)?
        .0;
    let sql = format!("{prefix}) SELECT conversation_id FROM top_chat");
    let mut stmt = snapshot.prepare(&sql)?;
    let rows = stmt.query_map(
        params![
            owner.user_id(),
            terms.exact_match,
            tokens,
            options.source,
            options.account,
            100000,
            0,
            attachments
        ],
        |r| r.get::<_, String>(0),
    )?;
    Ok(rows.collect::<rusqlite::Result<BTreeSet<_>>>()?)
}
pub(super) fn rank(
    snapshot: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    options: &ConversationSearchOptions<'_>,
    terms: &PreparedSearchTerms<'_>,
    tokens: &str,
    attachments: bool,
    exact_hits: &[Hit],
) -> Result<Vec<Hit>, Error> {
    if snapshot.is_autocommit() || !snapshot.is_readonly("main")? {
        return Err(Error::Unavailable);
    }
    let deadline = Deadline::start(snapshot, Duration::from_secs(2))?;
    let result = (|| {
        deadline.check()?;
        let skip = if options.match_type == "fuzzy" {
            exact_skip(snapshot, owner, options, terms, tokens, attachments)?
        } else {
            exact_hits.iter().map(|h| h.id.clone()).collect()
        };
        deadline.check()?;
        let mut ranker = Ranker {
            tokens: &terms.tokens,
            skip: &skip,
            positions: BTreeMap::new(),
            found: Vec::new(),
        };
        {
            let sql =
                format!("{TEXT_ROWS}{SCOPE} AND d.kind='contact' ORDER BY m.received_at DESC");
            let mut statement = snapshot.prepare(&sql)?;
            ranker.page(
                statement.query(params![owner.user_id(), options.source, options.account])?,
                &deadline,
            )?;
        }
        if !terms.fuzzy_match.is_empty() {
            let sql=format!("SELECT d.id FROM search_fts f CROSS JOIN search_documents d ON d.id=f.rowid JOIN conversations c ON c.id=d.conversation_id AND c.user_id=d.user_id WHERE {SCOPE} AND search_fts MATCH ?4 AND d.kind='message' ORDER BY rank LIMIT 5000");
            let ids = {
                let mut statement = snapshot.prepare(&sql)?;
                let rows = statement
                    .query_map(
                        params![
                            owner.user_id(),
                            options.source,
                            options.account,
                            terms.fuzzy_match
                        ],
                        |r| r.get::<_, i64>(0),
                    )?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                rows
            };
            deadline.check()?;
            if !ids.is_empty() {
                let sql=format!("{TEXT_ROWS}{SCOPE} AND d.kind='message' AND d.id IN(SELECT value FROM json_each(?4))");
                let mut statement = snapshot.prepare(&sql)?;
                let (count, _) = ranker.page(
                    statement.query(params![
                        owner.user_id(),
                        options.source,
                        options.account,
                        json!(ids).to_string()
                    ])?,
                    &deadline,
                )?;
                if count != ids.len() {
                    return Err(Error::Unavailable);
                }
            }
        } else {
            let sql = format!(
                "{TEXT_ROWS}{SCOPE} AND d.kind='message' AND d.id<?4 ORDER BY d.id DESC LIMIT 250"
            );
            let mut before = i64::MAX;
            loop {
                deadline.check()?;
                let mut statement = snapshot.prepare(&sql)?;
                let (count, last) = ranker.page(
                    statement.query(params![
                        owner.user_id(),
                        options.source,
                        options.account,
                        before
                    ])?,
                    &deadline,
                )?;
                if count < 250 {
                    break;
                }
                if last >= before {
                    return Err(Error::Unavailable);
                }
                before = last;
            }
        }
        // Stable ordering retains the first document encountered for an exact
        // ranking tie as legacy Python's insertion-ordered dict+stable sort.
        ranker.found.sort_by(Ranked::compare);
        let (offset, limit) = if options.match_type == "fuzzy" {
            (options.offset as usize, options.limit as usize)
        } else {
            (0, (options.limit as usize).saturating_sub(exact_hits.len()))
        };
        let selected: Vec<_> = ranker
            .found
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|r| r.doc)
            .collect();
        if selected.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt =
            snapshot.prepare(include_str!("conversation_search_fuzzy_projection.sql"))?;
        let mapped = stmt
            .query_map(params![owner.user_id(), json!(selected).to_string()], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    Hit {
                        id: r.get(1)?,
                        source: r.get(2)?,
                        sender: r.get(3)?,
                        identity: r.get(4)?,
                        account: r.get(5)?,
                        updated: r.get(6)?,
                        kind: r.get(7)?,
                        message_id: r.get(8)?,
                        body: r.get(9)?,
                        received: r.get(10)?,
                        display: r.get(11)?,
                        match_type: "fuzzy",
                    },
                ))
            })?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
        let mut actual = mapped;
        selected
            .into_iter()
            .map(|id| actual.remove(&id).ok_or(Error::Unavailable))
            .collect()
    })();
    deadline.finish(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_same_connection_deadline_interrupt_does_not_leak_to_next_request() {
        let db = Connection::open_in_memory().unwrap();
        db.busy_timeout(Duration::from_millis(30000)).unwrap();
        let budget = Deadline::start(&db, Duration::from_millis(10)).unwrap();
        let result=db.query_row("WITH RECURSIVE x(n) AS (SELECT 0 UNION ALL SELECT n+1 FROM x WHERE n<1000000000) SELECT sum(n) FROM x",[],|r|r.get::<_,i64>(0)).map_err(Error::Storage);
        assert!(budget.finish(result).is_err());
        assert_eq!(
            db.query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            30000
        );
        assert_eq!(
            db.query_row("SELECT 17", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            17
        );
    }
}
