//! Host-independent conversation storage and lookup. A host's navigation id owns its state;
//! callbacks never need to pretend that the host itself is a Channel or Thread screen.

use super::Conversation;
use crate::ui::{Device, Screen, State, channel, thread};
use rune::El;
use rune_kit::Kit;

impl State {
    /// Conversation-bearing states, including those owned by an ordinary screen.
    pub(in crate::ui) fn conversation_screens(
        &self,
    ) -> impl DoubleEndedIterator<Item = &(u64, Screen)> {
        self.hosted_conversations
            .iter()
            .chain(self.screens.iter())
            .map(|entry| {
                if let Screen::Ticket(t) = &entry.1
                    && let Some(c) = &t.comments.conversation
                {
                    c.as_ref()
                } else {
                    entry
                }
            })
    }

    pub(in crate::ui) fn conversation_screens_mut(
        &mut self,
    ) -> impl DoubleEndedIterator<Item = &mut (u64, Screen)> {
        self.hosted_conversations
            .iter_mut()
            .chain(self.screens.iter_mut())
            .map(|entry| {
                if matches!(&entry.1, Screen::Ticket(t) if t.comments.conversation.is_some()) {
                    let Screen::Ticket(t) = &mut entry.1 else {
                        unreachable!()
                    };
                    t.comments.conversation.as_deref_mut().unwrap()
                } else {
                    entry
                }
            })
    }

    pub(in crate::ui) fn conversation_at(&self, host: u64) -> &Screen {
        let screen = self
            .hosted_conversations
            .iter()
            .find(|(i, _)| *i == host)
            .map_or_else(|| self.screen(host), |(_, s)| s);
        if let Screen::Ticket(t) = screen
            && t.tab == crate::ui::ticket::Tab::Overview
            && let Some(c) = &t.comments.conversation
        {
            &c.1
        } else {
            screen
        }
    }

    pub(in crate::ui) fn conversation_top(&self) -> &Screen {
        self.conversation_at(*self.nav.top())
    }

    pub(in crate::ui) fn conversation_top_mut(&mut self) -> &mut Screen {
        let host = *self.nav.top();
        if let Some(i) = self
            .hosted_conversations
            .iter()
            .position(|(i, _)| *i == host)
        {
            &mut self.hosted_conversations[i].1
        } else {
            let screen = self.top_mut();
            if matches!(&*screen, Screen::Ticket(t) if t.tab == crate::ui::ticket::Tab::Overview && t.comments.conversation.is_some())
            {
                let Screen::Ticket(t) = screen else {
                    unreachable!()
                };
                &mut t.comments.conversation.as_deref_mut().unwrap().1
            } else {
                screen
            }
        }
    }

    pub(in crate::ui) fn open_conversations(&self) -> impl Iterator<Item = &Screen> {
        self.nav
            .entries()
            .iter()
            .rev()
            .map(|id| self.conversation_at(*id))
    }
}

impl Conversation {
    /// Mounting state is separate from drawing it: reads, draft writes and send completions
    /// continue to address this host even while a sheet or a reply thread covers it.
    /// Ticket integration is deliberately left for the next slice.
    #[allow(dead_code)]
    pub(crate) fn attach_channel(st: &mut State, host: u64, place: channel::Place) {
        let c = channel::build(st, place, false);
        Self::attach(st, host, Screen::Channel(c));
        channel::refresh_host(st);
    }

    #[allow(dead_code)]
    pub(crate) fn attach_thread(st: &mut State, host: u64, origin: String, id: u64, title: String) {
        let t = thread::build(st, origin, id, title, None, None);
        Self::attach(st, host, Screen::Thread(t));
        thread::refresh(st, id);
    }

    fn attach(st: &mut State, host: u64, state: Screen) {
        assert_eq!(
            *st.nav.top(),
            host,
            "attach a conversation to the current host"
        );
        assert!(
            !matches!(st.screen(host), Screen::Channel(_) | Screen::Thread(_)),
            "a conversation screen already owns its state"
        );
        st.hosted_conversations.retain(|(id, _)| *id != host);
        st.hosted_conversations.push((host, state));
    }

    /// Draw the exact existing list and composer in a host-owned layout, without a screen
    /// header or navigation actions. Callbacks use the state installed by `attach_*`.
    #[allow(dead_code)]
    pub(crate) fn hosted(st: &State, host: u64, shell: El, k: &Kit, device: &Device) -> El {
        let conversation = match st.conversation_at(host) {
            Screen::Channel(c) => Self::channel(c, k, device),
            Screen::Thread(t) => Self::thread(t, k, device),
            _ => return shell,
        };
        conversation.mount(shell)
    }
}
