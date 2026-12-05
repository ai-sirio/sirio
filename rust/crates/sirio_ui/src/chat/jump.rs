//! The count on the jump-to-latest button: the replies that began while the reader was away.

use super::{Chat, Entry, list_scroll};

/// Where in the transcript the reader left its tail, given what the list says now.
///
/// `left` is what the last frame remembered, `following` whether the list follows its tail, and
/// `len` how many rows the transcript holds. Following forgets the place; the first frame away
/// from the tail takes `len` as it; a transcript that shrank since (restored, cleared, a rewind)
/// pulls the place in with it, so no row of the old transcript is counted.
pub(super) fn reconcile(left: Option<usize>, following: bool, len: usize) -> Option<usize> {
    if following {
        return None;
    }
    Some(left.map_or(len, |at| at.min(len)))
}

/// The replies at row `left` or after: what the button says came in while the reader was away.
/// Tool rows, thoughts, notices and the reader's own messages are not replies, and a reply that
/// began before the reader left is not new, however much of it streamed since.
pub(super) fn fresh_replies(entries: &[Entry], left: usize) -> usize {
    entries
        .iter()
        .skip(left)
        .filter(|entry| matches!(entry, Entry::Assistant { .. }))
        .count()
}

impl Chat {
    /// Whether the reader is at the newest row: the list follows its tail, or its offset is at
    /// the scroll maximum. gpui engages the tail again at the layout after a frame's render and
    /// tells no one, so the render that comes right after a scroll lands on the newest row still
    /// reads "not following"; the second term is what that render can see. One rule for what a
    /// frame draws: the jump button, the place its count counts from, and the readout of both.
    pub(super) fn at_newest_row(&self) -> bool {
        self.list_state.is_following_tail() || list_scroll::sits_at_scroll_end(&self.list_state)
    }

    /// The number the jump-to-latest button shows: the replies that began after the reader left
    /// the tail. `left_tail_at` is kept by the last frame; a chat that never drew away from its
    /// tail has none, and counts nothing.
    pub(super) fn fresh_since_left(&self) -> usize {
        fresh_replies(
            &self.entries,
            self.left_tail_at.unwrap_or(self.entries.len()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::reply_meta::ReplyMeta;
    use crate::chat::{NoticeKind, parse_chat_markdown};

    fn user() -> Entry {
        Entry::User {
            text: "ask".into(),
            at: None,
        }
    }
    fn reply(text: &str) -> Entry {
        Entry::Assistant {
            text: text.into(),
            document: parse_chat_markdown(text),
            stream: None,
            meta: ReplyMeta::default(),
        }
    }
    fn tool() -> Entry {
        crate::chat::tests::test_tool_call("t1")
    }
    fn thought() -> Entry {
        Entry::Thought {
            text: "hm".into(),
            open: Default::default(),
            started: None,
            duration_ms: None,
        }
    }
    fn notice() -> Entry {
        Entry::Notice {
            text: "compacted".into(),
            kind: NoticeKind::Info,
        }
    }

    #[test]
    fn tool_rows_thoughts_notices_and_your_messages_do_not_count() {
        let entries = [user(), reply("a"), tool(), thought(), notice(), user(), reply("b")];
        assert_eq!(fresh_replies(&entries, 2), 1);
    }

    #[test]
    fn a_reply_begun_before_you_left_does_not_count() {
        let mut entries = vec![user(), reply("begun")];
        assert_eq!(fresh_replies(&entries, 2), 0);
        // It goes on streaming while the reader is away: still not new.
        entries[1] = reply(&"and on and on ".repeat(500));
        assert_eq!(fresh_replies(&entries, 2), 0);
    }

    #[test]
    fn each_reply_after_you_left_counts_once() {
        let entries = [user(), reply("a"), tool(), reply("b")];
        assert_eq!(fresh_replies(&entries, 1), 2);
    }

    #[test]
    fn an_index_past_the_end_counts_nothing() {
        assert_eq!(fresh_replies(&[reply("a")], 9), 0);
    }

    #[test]
    fn back_at_the_newest_row_the_place_is_forgotten() {
        assert_eq!(reconcile(Some(3), true, 10), None);
    }

    #[test]
    fn leaving_remembers_the_length_then() {
        assert_eq!(reconcile(None, false, 7), Some(7));
        assert_eq!(reconcile(Some(7), false, 12), Some(7));
    }

    #[test]
    fn a_transcript_that_shrank_clamps_the_place() {
        assert_eq!(reconcile(Some(9), false, 4), Some(4));
    }
}
