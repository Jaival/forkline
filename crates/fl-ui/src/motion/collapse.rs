//! An element whose height goes to or from 0.

use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Style, Window, px, relative, size,
};

/// `child` at `shown` (0 to 1) of its own height, the rest cut off at the
/// bottom. It takes the full width; `child` has no outer margin.
///
/// The height is measured when the child is drawn, so the first frame has to be
/// at 0 (it opens) or at 1 (it is open); [`super::presence`] and
/// [`super::ease_to`] both start there. A list that caches the heights of its
/// rows has to measure this one again on each frame.
///
/// Unlike the kit's `MotionReveal` it takes part in the layout while it is
/// open, so it neither flashes when it closes nor lags behind its content.
pub struct Collapse {
    id: ElementId,
    shown: f32,
    child: AnyElement,
}

impl Collapse {
    pub fn new(id: impl Into<ElementId>, shown: f32, child: impl IntoElement) -> Self {
        Self { id: id.into(), shown: shown.clamp(0., 1.), child: child.into_any_element() }
    }

    fn open(&self) -> bool {
        self.shown >= 1.
    }
}

impl IntoElement for Collapse {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Collapse {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        // Open or moving: a full column takes its room from the others.
        style.flex_shrink = 0.;
        if self.open() {
            let child = self.child.request_layout(window, cx);
            return (window.request_layout(style, [child], cx), ());
        }
        let height = window.with_element_state(id.expect("it has an id"), |height: Option<Pixels>, _| {
            let height = height.unwrap_or_default();
            (height, height)
        });
        style.size.height = (height * self.shown).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let height = if self.open() {
            self.child.prepaint(window, cx);
            bounds.size.height
        } else {
            let space = size(AvailableSpace::Definite(bounds.size.width), AvailableSpace::MinContent);
            let height = self.child.layout_as_root(space, window, cx).height;
            window.with_content_mask(Some(ContentMask { bounds }), |window| self.child.prepaint_at(bounds.origin, window, cx));
            height
        };
        let before = window.with_element_state(id.expect("it has an id"), |before: Option<Pixels>, _| (before, height));
        // Drawn with a height that is not right: once more.
        if self.shown > 0. && !self.open() && before.is_none_or(|before| (before - height).abs() > px(0.5)) {
            window.request_animation_frame();
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mask = (!self.open()).then_some(ContentMask { bounds });
        window.with_content_mask(mask, |window| self.child.paint(window, cx));
    }
}
