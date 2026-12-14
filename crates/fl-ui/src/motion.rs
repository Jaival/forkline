//! Short transitions: hover, overlays, tab switch, width changes.
//!
//! Every one runs on GPUI's animation element or the kit's `transition`, so
//! with Windows' "Animation effects" off (read by `gpui_kit::init`, see
//! `docs/research/gpui-animation.md`) each shows its end state at once.

use std::time::Duration;

use gpui_kit::base::motion::{Presence, Transition, transition};
use gpui_kit::component::animation::{Lerp as _, ease_out_cubic};
use gpui_kit::{
    AnimationExt as _, AnyElement, App, Div, ElementId, Entity, Hsla, InteractiveElement, Interactivity, IntoElement,
    ParentElement, RenderOnce, StatefulInteractiveElement, StyleRefinement, Styled, Window, div, px,
};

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
