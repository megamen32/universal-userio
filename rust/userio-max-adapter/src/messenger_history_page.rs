//! MAX interactive Messenger.history.refresh raw page planning. This is
//! independent of the existing SDK read_chat/read_message hashed projection.
//! A caller already admitted the exact MAX account, peer and conversation.
//! No route opening, permission creation, provider mutation or storage.
use super::ExistingHistoryScope;
use base64::{engine::general_purpose::URL_SAFE, Engine};
use serde_json::Value;
use std::{cmp::Reverse, fmt::Write};

#[derive(Debug, PartialEq, Eq)]
pub enum RefreshPageError {
    InvalidRequest,
    InvalidCursor,
    InvalidPage,
}

/// Raw provider rows selected in the same chronological order as the
/// existing Messenger history. Not a projected user response; the caller
/// must successfully project every selected row before returning a page.
#[derive(Debug, PartialEq)]
pub struct RawMaxRefreshPage {
    pub raw_rows: Vec<Value>,
    pub next_cursor: String,
    pub page_limit: usize,
}

pub(super) struct RefreshPagePlan<'a> {
    scope: &'a ExistingHistoryScope,
    conversation: &'a str,
    before: Option<i64>,
    page_limit: usize,
}

impl<'a> RefreshPagePlan<'a> {
    pub(super) fn prepare(
        scope: &'a ExistingHistoryScope,
        conversation: &'a str,
        limit: i64,
        cursor: &str,
    ) -> Result<Self, RefreshPageError> {
        if scope.account_ref.is_empty()
            || scope.peer.is_empty()
            || scope.own_sender.is_empty()
            || conversation.is_empty()
            || !(1..=100).contains(&limit)
            || cursor.chars().count() > 1024
        {
            return Err(RefreshPageError::InvalidRequest);
        }
        let before = if cursor.is_empty() {
            None
        } else {
            let bytes = URL_SAFE
                .decode(cursor)
                .map_err(|_| RefreshPageError::InvalidCursor)?;
            let value: Value =
                serde_json::from_slice(&bytes).map_err(|_| RefreshPageError::InvalidCursor)?;
            if value["account_ref"].as_str() != Some(&scope.account_ref)
                || value["conversation_id"].as_str() != Some(conversation)
                || value["peer_id"].as_str() != Some(&scope.peer)
            {
                return Err(RefreshPageError::InvalidCursor);
            }
            Some(
                value["before"]
                    .as_i64()
                    .filter(|v| *v > 0)
                    .ok_or(RefreshPageError::InvalidCursor)?,
            )
        };
        Ok(Self {
            scope,
            conversation,
            before,
            page_limit: limit.min(98) as usize,
        })
    }

    pub(super) fn backward(&self) -> i64 {
        // Native continuation is inclusive; reserve one boundary slot and
        // one lookahead slot, including at the native 100-record ceiling.
        (self.page_limit + 2) as i64
    }

    pub(super) fn before(&self) -> Option<i64> {
        self.before
    }

    pub(super) fn finish(self, rows: Vec<Value>) -> Result<RawMaxRefreshPage, RefreshPageError> {
        if rows.len() > self.backward() as usize {
            return Err(RefreshPageError::InvalidPage);
        }
        let mut selected = Vec::new();
        for row in rows {
            let time = row["time"]
                .as_i64()
                .filter(|v| *v > 0)
                .ok_or(RefreshPageError::InvalidPage)?;
            if row.get("chatId").is_some_and(|peer| {
                peer.as_str() != Some(&self.scope.peer)
                    && peer.as_i64().map(|n| n.to_string()).as_deref() != Some(&self.scope.peer)
            }) {
                return Err(RefreshPageError::InvalidPage);
            }
            if self.before.is_none_or(|before| time < before) {
                selected.push((time, row));
            }
        }
        // Python sorted(reverse=True) is stable, including equal timestamps.
        selected.sort_by_key(|(time, _)| Reverse(*time));
        let next_cursor = if selected.len() > self.page_limit {
            let oldest = selected[self.page_limit - 1].0;
            // Timestamp-only pagination cannot certify a tie at the edge.
            if selected[self.page_limit].0 == oldest {
                String::new()
            } else {
                self.encode_before(oldest)?
            }
        } else {
            String::new()
        };
        selected.truncate(self.page_limit);
        selected.reverse();
        if selected.iter().any(|(_, row)| row["id"].is_null()) {
            return Err(RefreshPageError::InvalidPage);
        }
        Ok(RawMaxRefreshPage {
            raw_rows: selected.into_iter().map(|(_, row)| row).collect(),
            next_cursor,
            page_limit: self.page_limit,
        })
    }

    fn encode_before(&self, before: i64) -> Result<String, RefreshPageError> {
        // Exact Python json.dumps insertion order, separators, ensure_ascii
        // and padded URL-safe Base64 (same format as the existing connector).
        let quote =
            |value: &str| serde_json::to_string(value).map_err(|_| RefreshPageError::InvalidPage);
        let utf8 = format!(
            r#"{{"account_ref": {}, "conversation_id": {}, "peer_id": {}, "before": {before}}}"#,
            quote(&self.scope.account_ref)?,
            quote(self.conversation)?,
            quote(&self.scope.peer)?,
        );
        let mut ascii = String::new();
        for ch in utf8.chars() {
            if (ch as u32) < 0x7f {
                ascii.push(ch);
            } else {
                let mut units = [0u16; 2];
                for unit in ch.encode_utf16(&mut units) {
                    write!(ascii, r"\u{unit:04x}").map_err(|_| RefreshPageError::InvalidPage)?;
                }
            }
        }
        let cursor = URL_SAFE.encode(ascii.as_bytes());
        if cursor.len() > 1024 {
            return Err(RefreshPageError::InvalidPage);
        }
        Ok(cursor)
    }
}
