use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Display {
    Now,
    Later,
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alert {
    Suppressed,
    CenterOnly,
    Popup { defer: bool, sound: bool },
}

pub(crate) fn delivery(foreground: bool, allowed: bool, display: Display, sound: bool) -> Alert {
    if foreground || !allowed {
        return Alert::Suppressed;
    }
    match display {
        Display::System => Alert::CenterOnly,
        Display::Now | Display::Later => Alert::Popup {
            defer: display == Display::Later,
            sound,
        },
    }
}

/// Guard short bursts of redelivery even after a native card has closed, been
/// dismissed or was suppressed in focus. This does not mark messages read.
#[derive(Default)]
pub(crate) struct Recent(VecDeque<(String, String, Instant)>);

impl Recent {
    const WINDOW: Duration = Duration::from_secs(120);
    const LIMIT: usize = 256;

    pub(crate) fn first(&mut self, chat: &str, message: &str, now: Instant) -> bool {
        while self
            .0
            .front()
            .is_some_and(|x| now.saturating_duration_since(x.2) >= Self::WINDOW)
        {
            self.0.pop_front();
        }
        if self.0.iter().any(|(c, m, _)| c == chat && m == message) {
            return false;
        }
        if self.0.len() == Self::LIMIT {
            self.0.pop_front();
        }
        self.0.push_back((chat.into(), message.into(), now));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_or_disabled_suppresses_visual_and_audio() {
        for display in [Display::Now, Display::Later, Display::System] {
            assert_eq!(delivery(true, true, display, true), Alert::Suppressed);
            assert_eq!(delivery(false, false, display, true), Alert::Suppressed);
        }
    }

    #[test]
    fn custom_audio_only_for_allowed_background_events_and_never_for_the_system_fallback() {
        assert_eq!(
            delivery(false, true, Display::Now, true),
            Alert::Popup {
                defer: false,
                sound: true
            }
        );
        assert_eq!(
            delivery(false, true, Display::Later, true),
            Alert::Popup {
                defer: true,
                sound: true
            }
        );
        assert_eq!(
            delivery(false, true, Display::Later, false),
            Alert::Popup {
                defer: true,
                sound: false
            }
        );
        assert_eq!(
            delivery(false, true, Display::System, true),
            Alert::CenterOnly
        );
    }

    #[test]
    fn duplicate_does_not_realert_after_focus_change_or_card_dismissal() {
        let mut recent = Recent::default();
        let now = Instant::now();
        assert!(recent.first("space/chats", "msg", now));
        assert!(!recent.first("space/chats", "msg", now + Duration::from_secs(10)));
        assert!(recent.first("other/chats", "msg", now));
        assert!(recent.first("space/chats", "next", now));
        assert!(recent.first("space/chats", "msg", now + Recent::WINDOW));
        for i in 0..2000 {
            assert!(recent.first("space/chats", &i.to_string(), now + Recent::WINDOW));
        }
        assert_eq!(recent.0.len(), Recent::LIMIT);
    }
}
