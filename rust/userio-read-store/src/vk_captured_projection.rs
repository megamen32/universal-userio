//! Pure, provider-independent decisions for the legacy captured-row VK adapter.
//! The caller supplies one already selected, authorized snapshot. Nothing
//! here reads a provider, looks up an account, grants a capability or mutates
//! history.
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CapturedRow<M> {
    pub message_id: String,
    pub sender: String,
    pub title: String,
    pub text: String,
    pub date: M,
    pub media_type: M,
    pub filename: M,
    pub out: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CapturedRead<'a> {
    ListChats,
    ReadChat { peer: &'a str, limit: Option<i64> },
    ReadMessage { peer: &'a str, stable_id: u64 },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ChatSummary<'a> {
    pub id: &'a str,
    pub title: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CapturedResult<'a, M> {
    Chats(Vec<ChatSummary<'a>>),
    Messages(Vec<&'a CapturedRow<M>>),
    Message(Option<&'a CapturedRow<M>>),
}

/// One immutable snapshot, no side effects. Stable IDs are produced by the
/// adapter's existing SHA-256 compatibility function, not by guessing a
/// provider ID or allocating a new identity.
pub(crate) fn project<'a, M>(
    rows: &'a [CapturedRow<M>],
    request: CapturedRead<'_>,
    stable_id: impl Fn(&str) -> u64,
) -> CapturedResult<'a, M> {
    match request {
        CapturedRead::ListChats => {
            let mut seen = BTreeSet::new();
            let chats = rows
                .iter()
                .filter(|row| !row.sender.is_empty() && seen.insert(row.sender.as_str()))
                .map(|row| ChatSummary {
                    id: &row.sender,
                    title: &row.title,
                })
                .collect();
            CapturedResult::Chats(chats)
        }
        CapturedRead::ReadChat { peer, limit } => {
            let mut matching: Vec<_> = rows.iter().filter(|row| row.sender == peer).collect();
            // Python's [:limit or 100], including a negative upper bound.
            let limit = limit.filter(|limit| *limit != 0).unwrap_or(100);
            let take = if limit < 0 {
                matching
                    .len()
                    .saturating_sub(usize::try_from(limit.unsigned_abs()).unwrap_or(usize::MAX))
            } else {
                usize::try_from(limit).unwrap_or(usize::MAX)
            };
            matching.truncate(take);
            CapturedResult::Messages(matching)
        }
        CapturedRead::ReadMessage {
            peer,
            stable_id: target,
        } => CapturedResult::Message(
            rows.iter()
                .find(|row| row.sender == peer && stable_id(&row.message_id) == target),
        ),
    }
}

/// Shape-only legacy history.refresh target before the existing authorization
/// and connector policy. The opaque cursor is never interpreted here; its
/// account/conversation binding belongs to the existing authorized caller.
/// This is not a request executor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HistoryRefreshTarget<'a> {
    pub conversation_id: &'a str,
    pub limit: u8,
    pub cursor: &'a str,
}

impl<'a> HistoryRefreshTarget<'a> {
    pub fn from_shape(conversation_id: &'a str, limit: u64, cursor: &'a str) -> Option<Self> {
        if !(1..=100).contains(&limit) || cursor.chars().count() > 1024 {
            return None;
        }
        Some(Self {
            conversation_id,
            limit: limit as u8,
            cursor,
        })
    }

    /// The provider's existing read-only page window. The caller still owns
    /// any provider read and its exact, independently bound offset. This
    /// calculation allocates no identity or cursor.
    pub fn window(&self, received_rows: usize) -> HistoryPageWindow {
        let page_limit = usize::from(self.limit.min(99));
        let take = received_rows.min(page_limit);
        HistoryPageWindow {
            page_limit,
            selected_indices: (0..take).rev().collect(),
            has_more: received_rows > page_limit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HistoryPageWindow {
    pub page_limit: usize,
    pub selected_indices: Vec<usize>,
    pub has_more: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, sender: &str, title: &str) -> CapturedRow<()> {
        CapturedRow {
            message_id: id.into(),
            sender: sender.into(),
            title: title.into(),
            text: String::new(),
            date: (),
            media_type: (),
            filename: (),
            out: false,
        }
    }

    fn fixture() -> Vec<CapturedRow<()>> {
        vec![
            row("vk-1", "p", "First"),
            row("27", "p", "Second"),
            row("vk-other", "777", "777"),
            row("vk-empty", "", ""),
        ]
    }

    fn synthetic_hash(id: &str) -> u64 {
        match id {
            "vk-1" => 1,
            "27" => 27,
            _ => 999,
        }
    }

    #[test]
    fn chat_list_keeps_order_first_title_and_skips_empty_sender() {
        let rows = fixture();
        assert_eq!(
            project(&rows, CapturedRead::ListChats, synthetic_hash),
            CapturedResult::Chats(vec![
                ChatSummary {
                    id: "p",
                    title: "First"
                },
                ChatSummary {
                    id: "777",
                    title: "777"
                },
            ])
        );
    }

    #[test]
    fn read_chat_keeps_reader_order_and_python_limits() {
        let rows = fixture();
        for (limit, expected) in [
            (None, 2),
            (Some(0), 2),
            (Some(-1), 1),
            (Some(-3), 0),
            (Some(i64::MIN), 0),
            (Some(1), 1),
        ] {
            let CapturedResult::Messages(messages) = project(
                &rows,
                CapturedRead::ReadChat { peer: "p", limit },
                synthetic_hash,
            ) else {
                panic!("wrong result arm")
            };
            assert_eq!(messages.len(), expected);
            if expected > 0 {
                assert_eq!(messages[0].message_id, "vk-1");
            }
        }
    }

    #[test]
    fn exact_message_ref_is_checked_inside_requested_peer() {
        let rows = fixture();
        assert_eq!(
            project(
                &rows,
                CapturedRead::ReadMessage {
                    peer: "p",
                    stable_id: 1
                },
                synthetic_hash
            ),
            CapturedResult::Message(Some(&rows[0]))
        );
        assert_eq!(
            project(
                &rows,
                CapturedRead::ReadMessage {
                    peer: "777",
                    stable_id: 1
                },
                synthetic_hash
            ),
            CapturedResult::Message(None)
        );
    }

    #[test]
    fn history_shape_and_unicode_cursor_bound_match_legacy() {
        let cursor = "λ".repeat(1024);
        assert!(HistoryRefreshTarget::from_shape("fictional", 1, &cursor).is_some());
        assert!(HistoryRefreshTarget::from_shape("fictional", 100, "").is_some());
        assert!(HistoryRefreshTarget::from_shape("fictional", 101, "").is_none());
        assert!(HistoryRefreshTarget::from_shape("fictional", 0, "").is_none());
        assert!(HistoryRefreshTarget::from_shape("fictional", 1, &"λ".repeat(1025)).is_none());
    }

    #[test]
    fn history_window_is_legacy_limited_reversed_and_never_invents_more() {
        let target = HistoryRefreshTarget::from_shape("fictional", 2, "").unwrap();
        assert_eq!(
            target.window(3),
            HistoryPageWindow {
                page_limit: 2,
                selected_indices: vec![1, 0],
                has_more: true
            }
        );
        assert_eq!(
            target.window(1),
            HistoryPageWindow {
                page_limit: 2,
                selected_indices: vec![0],
                has_more: false
            }
        );
        assert_eq!(target.window(0).selected_indices, Vec::<usize>::new());
        let target = HistoryRefreshTarget::from_shape("fictional", 100, "").unwrap();
        let window = target.window(100);
        assert_eq!(window.page_limit, 99);
        assert_eq!(window.selected_indices.len(), 99);
        assert_eq!(window.selected_indices[0], 98);
        assert_eq!(window.selected_indices[98], 0);
        assert!(window.has_more);
    }
}
