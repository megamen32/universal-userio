//! The ordinary VKMessengerProvider.history cursor, not the durable poll cursor.
//! The existing caller fixes the admitted account, peer and conversation;
//! these lexical observations never authorize a provider request or import.
use base64::{engine::general_purpose::URL_SAFE, Engine};
use serde_json::Value;
use std::fmt::Write;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VkCursorError {
    InvalidScope,
    InvalidCursor,
    InvalidPage,
}

#[derive(Debug)]
pub(crate) struct VkPersonalCursor<'a> {
    account: &'a str,
    peer: &'a str,
    conversation: &'a str,
    offset: u64,
    page_limit: u8,
}

impl<'a> VkPersonalCursor<'a> {
    pub(crate) fn prepare(
        account: &'a str,
        peer: &'a str,
        conversation: &'a str,
        limit: u8,
        cursor: &str,
    ) -> Result<Self, VkCursorError> {
        if account.is_empty()
            || conversation.is_empty()
            || !peer
                .parse::<i64>()
                .is_ok_and(|value| value != 0 && value.to_string() == peer)
            || !(1..=100).contains(&limit)
        {
            return Err(VkCursorError::InvalidScope);
        }
        let offset = if cursor.is_empty() {
            0
        } else {
            if cursor.len() > 1024 {
                return Err(VkCursorError::InvalidCursor);
            }
            let bytes = URL_SAFE
                .decode(cursor)
                .map_err(|_| VkCursorError::InvalidCursor)?;
            let value: Value =
                serde_json::from_slice(&bytes).map_err(|_| VkCursorError::InvalidCursor)?;
            if value["account_ref"].as_str() != Some(account)
                || value["peer_id"].as_str() != Some(peer)
                || value["conversation_id"].as_str() != Some(conversation)
            {
                return Err(VkCursorError::InvalidCursor);
            }
            value["offset"]
                .as_u64()
                .ok_or(VkCursorError::InvalidCursor)?
        };
        Ok(Self {
            account,
            peer,
            conversation,
            offset,
            page_limit: limit.min(99),
        })
    }

    pub(crate) fn peer(&self) -> &str {
        self.peer
    }

    pub(crate) fn offset(&self) -> u64 {
        self.offset
    }

    /// The one lookahead row is observed but not projected into the page.
    pub(crate) fn provider_count(&self) -> u8 {
        self.page_limit + 1
    }

    pub(crate) fn next_cursor(&self, observed_row_count: usize) -> Result<String, VkCursorError> {
        if observed_row_count > usize::from(self.provider_count()) {
            return Err(VkCursorError::InvalidPage);
        }
        if observed_row_count <= usize::from(self.page_limit) {
            return Ok(String::new());
        }
        let next_offset = self
            .offset
            .checked_add(u64::from(self.page_limit))
            .ok_or(VkCursorError::InvalidPage)?;
        // Match Python json.dumps insertion order, separators and ensure_ascii,
        // followed by padded URL-safe Base64. Existing cursors remain valid.
        let quote =
            |value: &str| serde_json::to_string(value).map_err(|_| VkCursorError::InvalidPage);
        let utf8 = format!(
            r#"{{"account_ref": {}, "peer_id": {}, "conversation_id": {}, "offset": {next_offset}}}"#,
            quote(self.account)?,
            quote(self.peer)?,
            quote(self.conversation)?,
        );
        let mut ascii = String::new();
        for ch in utf8.chars() {
            if (ch as u32) < 0x7f {
                ascii.push(ch);
            } else {
                let mut units = [0u16; 2];
                for unit in ch.encode_utf16(&mut units) {
                    write!(ascii, r"\u{unit:04x}").map_err(|_| VkCursorError::InvalidPage)?;
                }
            }
        }
        let cursor = URL_SAFE.encode(ascii.as_bytes());
        if cursor.len() > 1024 {
            return Err(VkCursorError::InvalidPage);
        }
        Ok(cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oversized_page_and_overflow_do_not_create_a_cursor() {
        let first = VkPersonalCursor::prepare("vk:42", "111", "chat", 2, "").unwrap();
        assert_eq!(first.next_cursor(4), Err(VkCursorError::InvalidPage));
        let raw = URL_SAFE.encode(br#"{"account_ref":"vk:42","peer_id":"111","conversation_id":"chat","offset":18446744073709551615}"#);
        let last = VkPersonalCursor::prepare("vk:42", "111", "chat", 2, &raw).unwrap();
        assert_eq!(last.next_cursor(3), Err(VkCursorError::InvalidPage));
    }
}
