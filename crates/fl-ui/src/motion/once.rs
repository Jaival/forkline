//! A clock for an animation that must play once.

use std::cell::Cell;
use std::time::{Duration, Instant};

use gpui_kit::{App, Window};

/// A clock that runs once, from its first use. [`super::play`] starts over when
/// its element leaves the screen and comes back, as a row of a list does; the
/// view keeps this one beside its data instead.
pub struct Once {
    duration: Duration,
    started: Cell<Option<Instant>>,
    over: Cell<bool>,
}

impl Once {
    pub fn new(duration: Duration) -> Self {
        Self { duration, started: Cell::new(None), over: Cell::new(false) }
    }

    /// It is over, so [`Self::at`] stays at 1.
    pub fn is_over(&self) -> bool {
        self.over.get()
    }

    /// The plain time (0 to 1). Call it while the view draws: until it is over,
    /// it asks for the next frame.
    pub fn at(&self, window: &Window, cx: &App) -> f32 {
        if self.over.get() {
            return 1.;
        }
        let now = cx.background_executor().now();
        let started = self.started.get().unwrap_or(now);
        self.started.set(Some(started));
        let t = (now - started).as_secs_f32() / self.duration.as_secs_f32();
        if t >= 1. || cx.reduce_motion() {
            self.over.set(true);
            return 1.;
        }
        window.request_animation_frame();
        t
    }
}
