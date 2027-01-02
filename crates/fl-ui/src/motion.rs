//! Short transitions: hover, overlays, tab switch, width changes; the line
//! ([`Line`]) and what opens in height ([`Collapse`]).
//!
//! Every one runs on GPUI's animation element or the kit's `transition`, so
//! with Windows' "Animation effects" off (read by `gpui_kit::init`, see
//! `docs/research/gpui-animation.md`) each shows its end state at once.

mod collapse;
mod line;
mod once;

use std::time::Duration;

use gpui_kit::base::motion::{Presence, Transition, transition};
use gpui_kit::component::animation::{Lerp as _, cubic_bezier, ease_out_cubic};
use gpui_kit::{
    AnimationExt as _, AnyElement, App, Div, ElementId, Entity, Hsla, InteractiveElement, Interactivity, IntoElement,
    ParentElement, RenderOnce, StatefulInteractiveElement, StyleRefinement, Styled, Window, div, px,
};

pub use collapse::Collapse;
pub use line::Line;
pub use once::Once;

/// Hover tint fade in and out.
pub const HOVER: Duration = Duration::from_millis(90);
/// Menu and palette open.
pub const MENU: Duration = Duration::from_millis(120);
/// Dialog open.
pub const DIALOG: Duration = Duration::from_millis(160);
/// A tab's content fading in when it becomes the shown tab.
pub const TAB: Duration = Duration::from_millis(120);
/// Sidebar <-> rail width change.
pub const SIDEBAR: Duration = Duration::from_millis(160);

// The animations of `docs/design/motion-plan.md`, by their number there.

/// A1: the line of a thread grows down as it opens.
pub const THREAD: Duration = Duration::from_millis(240);
/// A2: a branch for something new.
pub const ARRIVE: Duration = Duration::from_millis(280);
/// A3: the branch joins the line.
pub const MERGE: Duration = Duration::from_millis(420);
/// A4: a branch with a check mark.
pub const APPROVE: Duration = Duration::from_millis(320);
/// A5: the branch joins the line of the empty inbox.
pub const ALL_DONE: Duration = Duration::from_millis(500);
/// A6, D3: the logo and the ring move to the next value of a sync.
pub const SYNC_STEP: Duration = Duration::from_millis(260);
/// B1, B2: a row leaves or comes back.
pub const ROW: Duration = Duration::from_millis(140);
/// B3: the selection glides to another row.
pub const SELECT: Duration = Duration::from_millis(90);
/// B4: a row opens for something new.
pub const NEW_ROW: Duration = Duration::from_millis(160);
/// B5: an item turns to read.
pub const READ: Duration = Duration::from_millis(120);
/// C1: Thread to Diff and back.
pub const SWAP: Duration = Duration::from_millis(160);
/// C2: the next item opens.
pub const ITEM: Duration = Duration::from_millis(110);
/// C3: checks, commits or a resolved comment open.
pub const EXPAND: Duration = Duration::from_millis(140);
/// C4: the bar grows into the reply field.
pub const REPLY: Duration = Duration::from_millis(160);
/// D1: a file turns to viewed.
pub const VIEWED: Duration = Duration::from_millis(160);
/// D2: the ring of the checks moves to its next value.
pub const CHECKS_STEP: Duration = Duration::from_millis(200);
/// D4: the colours blend into another theme.
pub const THEME: Duration = Duration::from_millis(180);
/// D5: a number changes.
pub const NUMBER: Duration = Duration::from_millis(120);

/// How far a pane slides in [`SWAP`].
pub const SWAP_TRAVEL: f32 = 40.;
/// How far a row slides in [`ROW`].
pub const ROW_TRAVEL: f32 = 28.;
/// How far the text beside a new branch slides in.
pub const TEXT_TRAVEL: f32 = 6.;

/// Play `el` once, each time it mounts under `id`. `animator` gets the plain
/// time (0 to 1): split it with [`stage`] or [`stage_join`].
pub fn play<E: IntoElement + 'static>(
    id: impl Into<ElementId>,
    duration: Duration,
    el: E,
    animator: impl Fn(E, f32) -> E + 'static,
) -> impl IntoElement {
    el.with_animation(id, gpui_kit::Animation::new(duration), animator)
}

/// How far one part of an animation is at time `t`: it starts at `at` and takes
/// `d`, both parts of the whole duration.
pub fn stage(t: f32, at: f32, d: f32) -> f32 {
    ease_out_cubic(((t - at) / d).clamp(0., 1.))
}

/// [`stage`] for a branch that joins the line: it also starts slowly.
pub fn stage_join(t: f32, at: f32, d: f32) -> f32 {
    cubic_bezier(0.4, 0., 0.4, 1.)(((t - at) / d).clamp(0., 1.))
}

/// Fade `el` in while it slides down the last `travel` px into place. Plays
/// once each time `el` mounts under `id`.
pub fn enter<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    el: E,
    duration: Duration,
    travel: f32,
) -> impl IntoElement {
    el.with_animation(id, gpui_kit::Animation::new(duration).with_easing(ease_out_cubic), move |el, t| {
        // Opaque by mid-way: GPUI fades each primitive on its own, so a
        // half-faded surface shows its own shadow through it.
        el.opacity((t * 2.).min(1.)).top(px(-travel * (1. - t)))
    })
}

/// Fade a tab's content in (no slide: the tab bar stays still).
pub fn fade_in<E: IntoElement + Styled + 'static>(id: impl Into<ElementId>, el: E, duration: Duration) -> impl IntoElement {
    el.with_animation(id, gpui_kit::Animation::new(duration).with_easing(ease_out_cubic), |el, t| el.opacity(t))
}

/// Enter and exit progress (0..1) of something shown while `present`.
/// `None` once it has fully left: stop drawing it. Call it every frame,
/// shown or not; its state lives while it is called.
pub fn presence(id: impl Into<ElementId>, present: bool, duration: Duration, window: &mut Window, cx: &mut App) -> Option<f32> {
    let id: ElementId = id.into();
    let sample = Presence::new(id, present).transition(Transition::new(duration).ease(ease_out_cubic)).sample(window, cx);
    sample.should_render().then_some(sample.progress)
}

/// `el` at progress `t` of its enter (or, backwards, exit): faded, and
/// `travel` px above its place at 0.
pub fn surface<E: Styled>(el: E, t: f32, travel: f32) -> E {
    // Opaque from mid-way: GPUI fades each primitive on its own, so a
    // half-faded surface shows its own shadow through it.
    el.opacity((t * 2.).min(1.)).top(px(-travel * (1. - t)))
}

/// Over a closing copy: takes its clicks and wheel so it does nothing while
/// it fades out.
pub fn shield() -> Div {
    div().absolute().top_0().left_0().size_full().occlude()
}

/// An overlay (palette, dialog) kept on screen while it exits.
pub struct Exiting<T> {
    shown: Option<Entity<T>>,
}

impl<T> Default for Exiting<T> {
    fn default() -> Self {
        Self { shown: None }
    }
}

impl<T: 'static> Exiting<T> {
    /// What to draw this frame: the entity, its progress, and whether it is
    /// the live one (false: the closing copy). `live` is the open entity.
    pub fn sample(
        &mut self,
        id: &'static str,
        live: Option<&Entity<T>>,
        duration: Duration,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(Entity<T>, f32, bool)> {
        let t = presence(id, live.is_some(), duration, window, cx);
        if let Some(live) = live {
            self.shown = Some(live.clone());
        }
        match t {
            Some(t) => self.shown.clone().map(|e| (e, t, live.is_some())),
            None => {
                self.shown = None;
                None
            }
        }
    }
}

/// A value that eases to `target` whenever it changes (the sidebar width).
pub fn ease_to(id: impl Into<ElementId>, target: f32, duration: Duration, window: &mut Window, cx: &mut App) -> f32 {
    let id: ElementId = id.into();
    transition(id, target, Transition::new(duration).ease(ease_out_cubic), window, cx)
}

/// An element whose background fades between `rest` and `hover`, in place
/// of an instant `.hover(|s| s.bg(..))`. `hover: None` (a selected row)
/// keeps `rest`.
#[derive(IntoElement)]
pub struct HoverBg<E: Hoverable> {
    inner: E,
    rest: Hsla,
    hover: Option<Hsla>,
}

/// What [`hover_bg`] wraps: a stateful div (in tests, behind
/// `test_support`).
pub trait Hoverable: StatefulInteractiveElement + Styled + ParentElement + IntoElement + 'static {}

impl<E: StatefulInteractiveElement + Styled + ParentElement + IntoElement + 'static> Hoverable for E {}

/// Give `inner` (which must have its own id) a fading hover background.
/// For a row on its parent's colour, `rest` is `hover` at zero alpha.
pub fn hover_bg<E: Hoverable>(inner: E, rest: Hsla, hover: Option<Hsla>) -> HoverBg<E> {
    HoverBg { inner, rest, hover }
}

impl<E: Hoverable> ParentElement for HoverBg<E> {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.inner.extend(elements);
    }
}

impl<E: Hoverable> Styled for HoverBg<E> {
    fn style(&mut self) -> &mut StyleRefinement {
        self.inner.style()
    }
}

/// So a row can take the kit's `context_menu` around its hover.
impl<E: Hoverable> InteractiveElement for HoverBg<E> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.inner.interactivity()
    }
}

impl<E: Hoverable> RenderOnce for HoverBg<E> {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Tracked also while there is no hover colour, so a row that stops
        // being selected under the mouse shows its hover at once.
        let id = self.inner.interactivity().element_id.clone().expect("hover_bg needs an id");
        let hovered = window.use_keyed_state(ElementId::NamedChild(std::sync::Arc::new(id.clone()), "hovered".into()), cx, |_, _| false);
        let alpha = if *hovered.read(cx) && self.hover.is_some() { 1. } else { 0. };
        let alpha = transition(ElementId::NamedChild(std::sync::Arc::new(id), "hover-tint".into()), alpha, Transition::new(HOVER), window, cx);
        let hover = self.hover.unwrap_or(self.rest);
        self.inner.bg(self.rest.lerp(&hover, alpha)).on_hover(move |is, _, cx| {
            hovered.update(cx, |h, cx| {
                if *h != *is {
                    *h = *is;
                    cx.notify();
                }
            })
        })
    }
}
