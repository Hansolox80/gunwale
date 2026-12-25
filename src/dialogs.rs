//! When the messages of a page (`alert`, `confirm`, `prompt`) become too many.
//!
//! A page can open one after the other without an end, and each one blocks it. From the third in a
//! row on, the person can refuse the rest.

use std::time::{Duration, Instant};

/// Messages in a row that are shown as always.
const FREE: u32 = 2;
/// A message this long after the last one was closed is not in a row with it.
const SOON: Duration = Duration::from_secs(5);
/// Longest message shown (bytes): a page can send megabytes, and the engine would lay them all out.
pub const MESSAGE_LIMIT: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialog {
    /// The engine shows it.
    Plain,
    /// Shown with the choice of refusing the next ones.
    WithChoice,
    /// The person wants no more of them: answer "no" without showing anything.
    Refused,
}

/// The messages of the page in one tab.
#[derive(Debug, Default)]
pub struct DialogGuard {
    in_a_row: u32,
    last: Option<Instant>,
    refused: bool,
}

impl DialogGuard {
    /// The page opens a message at `now`.
    pub fn opens(&mut self, now: Instant) -> Dialog {
        if self.refused {
            return Dialog::Refused;
        }
        if self.last.is_none_or(|last| now.saturating_duration_since(last) > SOON) {
            self.in_a_row = 0;
        }
        self.in_a_row = self.in_a_row.saturating_add(1);
        self.last = Some(now);
        if self.in_a_row > FREE { Dialog::WithChoice } else { Dialog::Plain }
    }

    /// A message with the choice was closed at `now`.
    pub fn closed(&mut self, now: Instant, refuse_more: bool) {
        self.last = Some(now);
        self.refused |= refuse_more;
    }

    /// Another page is in the tab: the choice was about the one before.
    pub fn new_page(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_third_message_in_a_row_can_be_the_last_one() {
        let now = Instant::now();
        let mut guard = DialogGuard::default();
        assert_eq!(guard.opens(now), Dialog::Plain);
        assert_eq!(guard.opens(now + SOON), Dialog::Plain);
        assert_eq!(guard.opens(now + SOON), Dialog::WithChoice);
        // It stayed open for a minute: the next one still comes right after it.
        let later = now + Duration::from_secs(60);
        guard.closed(later, false);
        assert_eq!(guard.opens(later), Dialog::WithChoice);
        guard.closed(later, true);
        assert_eq!(guard.opens(later + Duration::from_secs(600)), Dialog::Refused);
        guard.new_page();
        assert_eq!(guard.opens(later), Dialog::Plain);
    }

    #[test]
    fn messages_now_and_then_are_not_in_a_row() {
        let mut guard = DialogGuard::default();
        let mut now = Instant::now();
        for _ in 0..10 {
            assert_eq!(guard.opens(now), Dialog::Plain);
            now += SOON + Duration::from_millis(1);
        }
    }
}
