//! What waits for its undo time before it is sent: "Done all" and Approve.
//! The view that made the change has the timer, and sends it or takes it
//! back. This list, one per account, lets the tray show it and undo it too.

use std::rc::Rc;
use std::time::{Duration, Instant};

use fl_types::Action;
use gpui_kit::{App, Context};

type TakeBack = Rc<dyn Fn(&mut App)>;

pub struct Undo {
    pub id: u64,
    /// The first of the changes, and how many there are.
    pub action: Action,
    pub total: u32,
    /// Where they go: "Inbox", "relay #12".
    pub place: String,
    /// How long the undo time is, and when it ends. `None`: they are being
    /// sent, and the engine does not list them yet.
    pub time: Duration,
    pub until: Option<Instant>,
    take_back: TakeBack,
}

#[derive(Default)]
pub struct Undos {
    last: u64,
    list: Vec<Undo>,
}

impl Undos {
    pub fn list(&self) -> &[Undo] {
        &self.list
    }

    /// How many changes are not in the action queue yet.
    pub fn changes(&self) -> u32 {
        self.list.iter().map(|u| u.total).sum()
    }

    /// Whether something can still be undone.
    pub fn waiting(&self) -> bool {
        self.list.iter().any(|u| u.until.is_some())
    }

    /// `total` changes like `action` are sent after `time`, unless
    /// `take_back` runs before.
    pub fn hold(
        &mut self,
        action: Action,
        total: u32,
        place: String,
        time: Duration,
        take_back: impl Fn(&mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.last += 1;
        let until = Some(cx.background_executor().now() + time);
        self.list.push(Undo { id: self.last, action, total, place, time, until, take_back: Rc::new(take_back) });
        cx.notify();
        self.last
    }

    /// The changes of `id` are on their way to the action queue. They stay
    /// until [`Self::clear_sent`], so that the tray does not blink.
    pub fn sending(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(undo) = self.list.iter_mut().find(|u| u.id == id) {
            undo.until = None;
            cx.notify();
        }
    }

    /// They were taken back, or did not go in.
    pub fn remove(&mut self, id: u64, cx: &mut Context<Self>) {
        self.list.retain(|u| u.id != id);
        cx.notify();
    }

    /// The tasks of the engine were read: they name what was sent.
    pub fn clear_sent(&mut self) {
        self.list.retain(|u| u.until.is_some());
    }

    /// What takes the changes of `id` back, while that is possible.
    pub fn take_back(&self, id: u64) -> Option<TakeBack> {
        self.list.iter().find(|u| u.id == id && u.until.is_some()).map(|u| u.take_back.clone())
    }
}
