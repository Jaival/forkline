//! Forkline's own icons (`DESIGN.md`, "Icons"): the two-colour navigation
//! icons, the marks of GitHub states, and the choice between the two list
//! styles ([`ListIcons`]).
//!
//! The one-colour drawings replace the kit's files under the same `IconName`s, so
//! menus and buttons show them with no extra code. Only what `IconName` cannot
//! do is here: a second colour, and the "Commit graph" marks.

use fl_types::IssueState;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{App, Div, Global, Hsla, IntoElement, ParentElement as _, SharedString, Styled as _, div, px, svg};

use crate::theme::{Palette, StateColor};
use crate::view_ref::ViewRef;

/// Settings key of the list style.
pub const LIST_ICONS_KEY: &str = "list_icons";

/// How lists, tabs and the reading pane draw a GitHub state (a GPUI global).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListIcons {
    /// GitHub's state shapes, drawn from the logo.
    #[default]
    Branch,
    /// Rows hang on one line: a square is a pull request, a circle an issue;
    /// a solid one is merged or done.
    Graph,
}

impl Global for ListIcons {}

impl ListIcons {
    /// The saved choice; anything else is the default.
    pub fn from_setting(value: Option<&str>) -> Self {
        if value == Some("\"graph\"") { Self::Graph } else { Self::Branch }
    }

    pub fn setting(self) -> (&'static str, String) {
        let name = match self {
            Self::Branch => "\"branch\"",
            Self::Graph => "\"graph\"",
        };
        (LIST_ICONS_KEY, name.to_owned())
    }

    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
}

/// What a row, a tab or the reading header says about its item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    PrOpen,
    PrDraft,
    PrMerged,
    PrClosed,
    IssueOpen,
    IssueClosed,
    /// A notification without a cached issue or pull request.
    Notification,
}

impl Mark {
    pub fn new(is_pr: bool, state: Option<IssueState>, draft: bool) -> Self {
        match (is_pr, state) {
            (_, None) => Self::Notification,
            (true, Some(IssueState::Open)) if draft => Self::PrDraft,
            (true, Some(IssueState::Open)) => Self::PrOpen,
            (true, Some(IssueState::Merged)) => Self::PrMerged,
            (true, Some(IssueState::Closed)) => Self::PrClosed,
            (false, Some(IssueState::Open)) => Self::IssueOpen,
            (false, Some(_)) => Self::IssueClosed,
        }
    }

    pub fn color(self, p: &Palette) -> StateColor {
        match self {
            Self::PrOpen | Self::IssueOpen => p.open,
            Self::PrMerged | Self::IssueClosed => p.merged,
            Self::PrClosed => p.closed,
            Self::PrDraft | Self::Notification => p.neutral,
        }
    }

    fn path(self, style: ListIcons) -> &'static str {
        match (self, style) {
            (Self::Notification, _) => "icons/bell.svg",
            (Self::PrOpen, ListIcons::Branch) => "icons/git-pull-request.svg",
            (Self::PrDraft, ListIcons::Branch) => "icons/git-pull-request-draft.svg",
            (Self::PrMerged, ListIcons::Branch) => "icons/git-merge.svg",
            (Self::PrClosed, ListIcons::Branch) => "icons/git-pull-request-closed.svg",
            (Self::IssueOpen, ListIcons::Branch) => "icons/circle-dot.svg",
            (Self::IssueClosed, ListIcons::Branch) => "icons/circle-check.svg",
            (Self::PrOpen, ListIcons::Graph) => "graph/pr-open.svg",
            (Self::PrDraft, ListIcons::Graph) => "graph/pr-draft.svg",
            (Self::PrMerged, ListIcons::Graph) => "graph/pr-merged.svg",
            (Self::PrClosed, ListIcons::Graph) => "graph/pr-closed.svg",
            (Self::IssueOpen, ListIcons::Graph) => "graph/issue-open.svg",
            (Self::IssueClosed, ListIcons::Graph) => "graph/issue-closed.svg",
        }
    }

    /// The mark in `style`; the caller sets its size and colour.
    pub fn icon(self, style: ListIcons) -> Icon {
        Icon::empty().path(self.path(style))
    }
}

/// The line between the marks of one group, drawn over a row ([`ListIcons::Graph`]).
/// `center`: the mark's centre from the row's left edge. `up` / `down`: whether
/// the line goes on to the row above / below.
pub fn graph_line(center: f32, up: bool, down: bool, p: &Palette) -> Div {
    let part = |on: bool| div().flex_1().w(px(1.5)).when(on, |d| d.bg(p.border_strong));
    div()
        .absolute()
        // One pixel into the next row: at 125 % a row ends on half a pixel,
        // which would leave a seam in the line.
        .top(px(-1.))
        .bottom(px(-1.))
        .left(px(center - 0.75))
        .flex()
        .flex_col()
        // Room for a 16 px mark and 3 px of air on each side.
        .gap(px(22.))
        .child(part(up))
        .child(part(down))
}

/// The file name part of a view's two layers (`nav/<name>-stem.svg`,
/// `nav/<name>-branch.svg`), for the views in the navigation.
fn layers(view: &ViewRef) -> Option<&'static str> {
    Some(match view {
        ViewRef::Home => "home",
        ViewRef::Inbox => "inbox",
        ViewRef::Pulls { .. } => "pulls",
        ViewRef::Issues { .. } => "issues",
        ViewRef::Reviews => "reviews",
        ViewRef::Repos => "repos",
        ViewRef::Starred => "starred",
        ViewRef::Explore => "explore",
        ViewRef::Search { .. } => "search",
        ViewRef::Repo { .. } | ViewRef::Issue { .. } | ViewRef::Pr { .. } | ViewRef::Settings => return None,
    })
}

/// A navigation icon: one `rest` colour, or, when selected, the logo's two
/// (the stem in the text colour, the branch in the accent).
pub fn nav(view: &ViewRef, size: f32, selected: bool, rest: Hsla, p: &Palette) -> impl IntoElement + use<> {
    let root = div().relative().flex_none().size(px(size));
    match layers(view).filter(|_| selected) {
        Some(name) => {
            let layer = |part: &str, color: Hsla| {
                svg().path(SharedString::from(format!("nav/{name}-{part}.svg"))).absolute().size_full().text_color(color)
            };
            root.child(layer("stem", p.text_strong)).child(layer("branch", p.accent_text))
        }
        None => root.child(Icon::new(view.icon()).with_size(px(size)).text_color(rest)),
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::AssetSource as _;

    use super::*;
    use crate::assets::AppAssets;

    const MARKS: [Mark; 7] = [
        Mark::PrOpen,
        Mark::PrDraft,
        Mark::PrMerged,
        Mark::PrClosed,
        Mark::IssueOpen,
        Mark::IssueClosed,
        Mark::Notification,
    ];

    #[test]
    fn every_drawing_is_one_of_ours() {
        let own = |path: &str| {
            let bytes = AppAssets.load(path).unwrap().unwrap_or_else(|| panic!("{path} is missing"));
            assert!(String::from_utf8_lossy(&bytes).contains("viewBox=\"2 2 16 16\""), "{path} is not our drawing");
        };
        for mark in MARKS {
            own(mark.path(ListIcons::Branch));
            own(mark.path(ListIcons::Graph));
        }
        for view in [
            ViewRef::Home,
            ViewRef::Inbox,
            ViewRef::Pulls { repo_id: None },
            ViewRef::Issues { repo_id: None },
            ViewRef::Reviews,
            ViewRef::Repos,
            ViewRef::Starred,
            ViewRef::Explore,
            ViewRef::Search { q: String::new() },
        ] {
            let name = layers(&view).unwrap();
            own(&format!("nav/{name}-stem.svg"));
            own(&format!("nav/{name}-branch.svg"));
        }
    }

    #[test]
    fn a_mark_follows_the_state() {
        assert_eq!(Mark::new(true, Some(IssueState::Open), false), Mark::PrOpen);
        assert_eq!(Mark::new(true, Some(IssueState::Open), true), Mark::PrDraft);
        // GitHub keeps the draft flag on a closed or merged pull request.
        assert_eq!(Mark::new(true, Some(IssueState::Merged), true), Mark::PrMerged);
        assert_eq!(Mark::new(true, Some(IssueState::Closed), true), Mark::PrClosed);
        assert_eq!(Mark::new(false, Some(IssueState::Closed), false), Mark::IssueClosed);
        assert_eq!(Mark::new(true, None, false), Mark::Notification);
    }

    #[test]
    fn the_setting_round_trips_and_bad_values_are_the_default() {
        for style in [ListIcons::Branch, ListIcons::Graph] {
            assert_eq!(ListIcons::from_setting(Some(&style.setting().1)), style);
        }
        assert_eq!(ListIcons::from_setting(None), ListIcons::Branch);
        assert_eq!(ListIcons::from_setting(Some("7")), ListIcons::Branch);
    }
}
