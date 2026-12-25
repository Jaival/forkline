//! Repo page: name and facts, two doors to the repo's open pull requests and
//! issues, and the recent commits; beside them stars, languages, releases and
//! contributors. `p` pins.

mod languages;

use fl_db::queries::{repo, sync};
use fl_types::{CheckState, CommitRow, RepoOverview, Scope, StarPoint, SyncError, SyncSource};
use fl_ui::avatar;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, PathBuilder, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TestSupportExt as _, Window, canvas, div, fill, point, px, relative, rgb, size,
};

use super::repos::{set_pinned, set_sync_mine};
use super::{Built, Load, TogglePin};
use crate::bench;
use crate::github::github_url;
use crate::icons::{ListIcons, Mark};
use crate::motion::{DropdownMenu as _, hover_bg};
use crate::parts::{DOT, branch_end, dot, stem, stem_gap};
use crate::repo_color;
use crate::store::{self, Store};
use crate::sync_text;
use crate::text::{ago, grouped};
use crate::theme::{ActivePalette as _, RADIUS_LG, TextScale as _, scaled};
use crate::view_ref::ViewRef;
use crate::workspace::OpenView;

/// The text's distance from the edges of the sheet.
const LEFT: f32 = 44.;
const RIGHT: f32 = 51.;
/// The widest page.
const WIDTH: f32 = 1090.;
/// The column beside the commits; under them when they have less than
/// `COMMITS_MIN`.
const ASIDE: f32 = 270.;
const COMMITS_MIN: f32 = 520.;
const COLUMN_GAP: f32 = 58.;

/// A commit: its height, the middle of the line, the dot of a branch off it,
/// and the start of the text.
const COMMIT_ROW: f32 = 37.;
const STEM: f32 = 5.;
const DOT_CENTER: f32 = 18.;
const COMMIT_LEFT: f32 = 35.;

pub struct RepoView {
    store: Entity<Store>,
    repo_id: i64,
    /// `Ready(None)`: the repository is not in the local cache.
    load: Load<Option<Box<RepoOverview>>>,
    /// Why its last sync failed, if it did.
    problem: Option<SyncError>,
    /// Reads `problem`; a newer read drops the one before.
    problem_read: Task<()>,
    /// Bumped per read; a stale read is dropped.
    generation: u32,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _store: [Subscription; 2],
}

/// `YYYY-MM-DD` (UTC) of unix seconds.
fn date(secs: i64) -> String {
    // Howard Hinnant's civil_from_days.
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

impl RepoView {
    pub fn build(store: Entity<Store>, repo_id: i64, _: &mut Window, cx: &mut App) -> Built {
        let view = cx.new(|cx| {
            let _store = [
                store::on_change(cx, &store, Scope::REPOS | Scope::ISSUES, Self::read),
                store::on_change(cx, &store, Scope::SYNC, Self::read_problem),
            ];
            let mut this = Self {
                store,
                repo_id,
                load: Load::Loading,
                problem: None,
                problem_read: Task::ready(()),
                generation: 0,
                scroll: ScrollHandle::new(),
                focus: cx.focus_handle(),
                _store,
            };
            this.read(cx);
            this.read_problem(cx);
            this
        });
        let focus = view.read(cx).focus.clone();
        Built { view: view.into(), focus }
    }

    /// Read the overview in the background; the old one stays on screen.
    fn read(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let (generation, id) = (self.generation, self.repo_id);
        let task = self.store.read(cx).read(cx, move |c| repo::overview(c, id));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.load = match result {
                    Ok(o) => Load::Ready(o.map(Box::new)),
                    Err(e) => Load::Failed(e.to_string().into()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Read what sync says about it: much less than the overview, and much
    /// more often.
    fn read_problem(&mut self, cx: &mut Context<Self>) {
        let id = self.repo_id;
        let task = self.store.read(cx).read(cx, move |c| sync::repo_error(c, id));
        self.problem_read = cx.spawn(async move |this, cx| {
            let Ok(problem) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.problem != problem {
                    this.problem = problem;
                    cx.notify();
                }
            });
        });
    }

    fn toggle_pin(&mut self, _: &TogglePin, _: &mut Window, cx: &mut Context<Self>) {
        if let Load::Ready(Some(o)) = &self.load {
            set_pinned(&self.store, o.id, !o.pinned, cx);
        }
    }

    #[cfg(test)]
    pub(super) fn overview(&self) -> Option<&RepoOverview> {
        match &self.load {
            Load::Ready(Some(o)) => Some(o),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn is_missing(&self) -> bool {
        matches!(self.load, Load::Ready(None))
    }
}

/// Why the page may be old, and what to do.
fn problem(o: &RepoOverview, error: &SyncError, cx: &App) -> impl IntoElement + use<> {
    let p = *cx.palette();
    let source = SyncSource::Repo { id: o.id, name: format!("{}/{}", o.owner, o.name) };
    let why = sync_text::source_problem(&source, error);
    h_flex()
        .id("repo-problem")
        .test_support()
        .aria_label(why.clone())
        .gap(px(9.))
        .text_secondary()
        .text_color(p.text_body)
        .child(Icon::new(IconName::Close).with_size(px(16.)).flex_none().text_color(p.pending.fg))
        .child(div().min_w_0().child(why))
}

/// Everything under the top row. The second column goes under the first when
/// both do not fit.
fn page(o: &RepoOverview, error: Option<&SyncError>, cx: &App) -> Div {
    let main = v_flex()
        // Beside the second column it takes all the free width.
        .flex_grow(1000.)
        .flex_basis(scaled(COMMITS_MIN))
        .min_w_0()
        .gap(px(25.))
        .child(doors(o, cx))
        .child(section(format!("Recent commits on {}", o.default_branch), None, commits(o, cx), cx));
    let aside = h_flex()
        .flex_grow(1.)
        .flex_basis(scaled(ASIDE))
        .flex_wrap()
        .items_start()
        .gap_x(px(COLUMN_GAP))
        .gap_y(px(24.))
        .children(
            [
                section("Stars", growth(&o.star_history), stars(o, cx), cx),
                section("Languages", None, languages(o, cx), cx),
                section("Releases", None, releases(o, cx), cx),
                section("Top contributors", None, contributors(o, cx), cx),
            ]
            .map(|section| section.w(scaled(ASIDE))),
        );
    v_flex()
        .w_full()
        .max_w(px(WIDTH))
        .pl(px(LEFT))
        .pr(px(RIGHT))
        .pt(px(11.))
        .pb(px(30.))
        .gap(px(31.))
        .children(error.map(|error| problem(o, error, cx)))
        .child(head(o, cx))
        .child(h_flex().flex_wrap().items_start().gap_x(px(COLUMN_GAP)).gap_y(px(31.)).child(main).child(aside))
}

/// Name, description and facts.
fn head(o: &RepoOverview, cx: &App) -> Div {
    let p = *cx.palette();
    let count = |id: &'static str, icon: Icon, n: u32, tip: String| {
        h_flex()
            .id(id)
            .gap(px(6.))
            .child(icon.with_size(px(14.)))
            .child(grouped(n))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
    };
    let (star, mine) = if o.starred {
        (Icon::empty().path("icons/star-fill.svg").text_color(p.star), ", one from you")
    } else {
        (Icon::new(IconName::Star), "")
    };
    let branch = h_flex().gap(px(6.)).child("Default branch").child(
        div().font_family(cx.theme().mono_font_family.clone()).text_color(p.accent_text).child(o.default_branch.clone()),
    );
    v_flex()
        .child(div().text_reading_title().font_weight(FontWeight::SEMIBOLD).text_color(p.text_strong).child(o.name.clone()))
        .child(
            div()
                .pt(px(4.))
                .text_body()
                .text_color(p.text_body)
                .child(o.description.clone().unwrap_or_else(|| "No description.".into())),
        )
        .child(
            h_flex()
                .pt(px(11.))
                .flex_wrap()
                .gap_x(px(18.))
                .gap_y(px(4.))
                .text_secondary()
                .text_color(p.text_muted)
                .child(count("repo-stars", star, o.stars, format!("{} stars{mine}", grouped(o.stars))))
                .child(count("repo-forks", Icon::new(IconName::GitFork), o.forks, format!("{} forks", grouped(o.forks))))
                .child(branch)
                .child(o.license.clone().unwrap_or_else(|| "No license".into())),
        )
}

/// The ways into the repo's open pull requests and issues.
fn doors(o: &RepoOverview, cx: &App) -> Div {
    let p = *cx.palette();
    let door = |id: &'static str, mark: Mark, count: u32, label: &'static str, view: ViewRef| {
        let door = h_flex()
            .id(id)
            .test_support()
            .flex_1()
            .min_w_0()
            .h(scaled(47.))
            .pl(px(15.))
            .pr(px(13.))
            .gap(px(9.))
            .rounded(RADIUS_LG)
            .border_1()
            .border_color(p.edge)
            .text_body()
            .text_color(p.text_body)
            .cursor_pointer()
            .on_click(move |_, window, cx| window.dispatch_action(Box::new(OpenView(view.clone())), cx))
            .child(mark.icon(ListIcons::get(cx)).with_size(px(16.)).flex_none().text_color(mark.color(&p).fg))
            .child(div().text_dialog_title().font_weight(FontWeight::SEMIBOLD).text_color(p.text_strong).child(grouped(count)))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(Icon::new(IconName::ChevronRight).with_size(px(14.)).flex_none().text_color(p.text_muted));
        hover_bg(door, p.raised, Some(p.highlight))
    };
    let repo_id = Some(o.id);
    h_flex()
        .gap(px(9.))
        .child(door("repo-open-prs", Mark::PrOpen, o.open_prs, "open pull requests", ViewRef::Pulls { repo_id }))
        .child(door("repo-open-issues", Mark::IssueOpen, o.open_issues, "open issues", ViewRef::Issues { repo_id }))
}

/// A title, a `note` at the end of its line, and what goes under it.
fn section(title: impl Into<SharedString>, note: Option<String>, body: impl IntoElement, cx: &App) -> Div {
    let p = *cx.palette();
    v_flex()
        .gap(px(7.))
        .child(
            h_flex()
                .justify_between()
                .child(div().text_body().font_weight(FontWeight::SEMIBOLD).text_color(p.text_strong).child(title.into()))
                .children(note.map(|note| div().text_small().text_color(p.text_muted).child(note))),
        )
        .child(body)
}

/// What a section without content says.
fn nothing(text: &'static str, cx: &App) -> Div {
    div().text_secondary().text_color(cx.palette().text_muted).child(text)
}

fn commits(o: &RepoOverview, cx: &App) -> Div {
    if o.commits.is_empty() {
        return nothing("No cached commits. Pin this repository to sync them.", cx);
    }
    let now = fl_sync::now();
    v_flex().children(o.commits.iter().enumerate().map(|(ix, commit)| commit_row(ix, commit, now, cx)))
}

/// A commit on the branch's line. One with failed checks hangs beside it.
fn commit_row(ix: usize, commit: &CommitRow, now: i64, cx: &App) -> AnyElement {
    let p = *cx.palette();
    let checks = commit.check_state.as_deref().and_then(CheckState::parse);
    let on_line = |mark: Div| vec![stem_gap(STEM, 13., p.bg).child(mark)];
    let (mark, status) = match checks {
        Some(CheckState::Failure) => {
            (branch_end(STEM, DOT_CENTER, scaled(COMMIT_ROW / 2.), p.closed.fg).into(), Some(("Checks failed", p.closed.fg)))
        }
        Some(CheckState::Pending) => (
            on_line(div().size(px(9.)).rounded_full().border_2().border_color(p.pending.fg)),
            Some(("Checks running", p.pending.fg)),
        ),
        Some(CheckState::Success) | None => (on_line(dot(DOT, p.text_muted)), None),
    };
    let day = date(commit.authored_at);
    let tip = if checks == Some(CheckState::Success) { format!("{day} \u{b7} Checks passed") } else { day };
    h_flex()
        .id(("repo-commit", ix))
        .relative()
        .h(scaled(COMMIT_ROW))
        .pl(px(COMMIT_LEFT))
        .gap(px(11.))
        .child(stem(STEM, ix > 0, true, &p))
        .children(mark)
        .child(div().min_w_0().truncate().text_body().text_color(p.text).child(commit.headline.clone()))
        .children(status.map(|(text, color)| {
            div().flex_none().text_small().font_weight(FontWeight::MEDIUM).text_color(color).child(text)
        }))
        .child(
            h_flex()
                .flex_none()
                .ml_auto()
                .gap(px(13.))
                .text_small()
                .text_color(p.text_muted)
                .child(commit.author.clone().unwrap_or_else(|| "unknown".into()))
                .child(div().font_family(cx.theme().mono_font_family.clone()).child(commit.oid.chars().take(7).collect::<String>()))
                .child(div().min_w(scaled(36.)).text_right().child(ago(now - commit.authored_at))),
        )
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .into_any_element()
}

/// "+97 in 60 days", from the first known day to the last.
fn growth(history: &[StarPoint]) -> Option<String> {
    let [first, .., last] = history else { return None };
    let sign = if last.stars < first.stars { '\u{2212}' } else { '+' };
    let days = last.day - first.day;
    let s = if days == 1 { "" } else { "s" };
    Some(format!("{sign}{} in {days} day{s}", grouped(last.stars.abs_diff(first.stars))))
}

fn stars(o: &RepoOverview, cx: &App) -> Div {
    if o.star_history.len() < 2 {
        return nothing("Not enough history yet.", cx);
    }
    div().h(scaled(53.)).child(sparkline(o.star_history.iter().map(|day| day.stars).collect(), cx.palette().accent))
}

/// A line through the star counts, scaled into its box, with a dot on the last.
fn sparkline(values: Vec<u32>, color: Hsla) -> impl IntoElement {
    const DOT: f32 = 7.;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            // The dot stays inside the box.
            let bounds = bounds.inset(px(DOT / 2.));
            let min = values.iter().copied().min().unwrap_or(0) as f32;
            let span = (values.iter().copied().max().unwrap_or(0) as f32 - min).max(1.);
            let last = (values.len() - 1) as f32;
            let at = |i: usize| {
                let up = (values[i] as f32 - min) / span;
                bounds.origin + point(bounds.size.width * (i as f32 / last), bounds.size.height * (1. - up))
            };
            let mut path = PathBuilder::stroke(px(2.));
            path.move_to(at(0));
            for i in 1..values.len() {
                path.line_to(at(i));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
            let end = Bounds::centered_at(at(values.len() - 1), size(px(DOT), px(DOT)));
            window.paint_quad(fill(end, color).corner_radii(px(DOT / 2.)));
        },
    )
    .size_full()
}

/// A line of the second column.
fn line(cx: &App) -> Div {
    h_flex().h(scaled(25.)).gap(px(8.)).text_secondary().text_color(cx.palette().text_body)
}

/// The value at the end of a [`line`].
fn value(text: String, cx: &App) -> Div {
    div().flex_none().ml_auto().text_small().text_color(cx.palette().text_muted).child(text)
}

fn languages(o: &RepoOverview, cx: &App) -> Div {
    let shares = languages::shares(&o.languages);
    if shares.is_empty() {
        return nothing("No language data.", cx);
    }
    let color = |name: &str| languages::color(name).map_or(cx.palette().text_faint, |hex| rgb(hex).into());
    let bar = h_flex().h(px(6.)).mb(px(5.)).gap(px(2.)).children(
        shares.iter().map(|(name, share)| div().h_full().min_w(px(5.)).w(relative(share / 100.)).rounded(px(3.)).bg(color(name))),
    );
    v_flex().child(bar).children(shares.iter().map(|(name, share)| {
        line(cx).child(dot(DOT, color(name))).child(div().min_w_0().truncate().child(name.clone())).child(value(format!("{share:.1}%"), cx))
    }))
}

fn releases(o: &RepoOverview, cx: &App) -> Div {
    if o.releases.is_empty() {
        return nothing("No releases.", cx);
    }
    let now = fl_sync::now();
    v_flex().children(o.releases.iter().enumerate().map(|(ix, release)| {
        line(cx)
            .id(("repo-release", ix))
            .child(div().flex_none().font_family(cx.theme().mono_font_family.clone()).child(release.tag.clone()))
            .child(div().min_w_0().truncate().child(release.name.clone().unwrap_or_default()))
            .when_some(release.published_at, |d, at| {
                d.child(value(ago(now - at), cx)).tooltip(move |window, cx| Tooltip::new(date(at)).build(window, cx))
            })
    }))
}

fn contributors(o: &RepoOverview, cx: &App) -> Div {
    if o.contributors.is_empty() {
        return nothing("No contributor data.", cx);
    }
    v_flex().children(o.contributors.iter().map(|person| {
        line(cx)
            .child(avatar(&person.login, 18., cx.palette().avatar(&person.login)))
            .child(div().min_w_0().truncate().child(person.login.clone()))
            .child(value(grouped(person.contributions), cx))
    }))
}

impl RepoView {
    /// Whose repository it is, and what to do with it.
    fn top(&self, o: &RepoOverview, cx: &App) -> Div {
        let p = *cx.palette();
        let (id, pinned) = (o.id, o.pinned);
        let full_name = format!("{}/{}", o.owner, o.name);
        let url = github_url(&full_name, None, false);
        let button = |id: &'static str| Button::new(id).small().ghost().text_color(p.text_muted);
        let icon = |icon: IconName| Icon::new(icon).with_size(px(15.));
        let pin = Button::new("repo-pin")
            .small()
            .map(|b| if pinned { b.ghost().text_color(p.text_muted) } else { b.primary() })
            .icon(icon(IconName::Pin))
            .label(if pinned { "Unpin" } else { "Pin" })
            .tooltip(if pinned { "Unpin (P)" } else { "Pin (P)" })
            .on_click({
                let store = self.store.clone();
                move |_, _, cx| set_pinned(&store, id, !pinned, cx)
            });
        h_flex()
            .flex_none()
            .pt(px(11.))
            .pl(px(LEFT))
            .pr(px(12.))
            .gap(px(8.))
            .text_secondary()
            .text_color(p.text_muted)
            .child(repo_color::dot(&full_name, cx))
            .child(div().flex_1().min_w_0().truncate().child(o.owner.clone()))
            .child(
                h_flex()
                    .flex_none()
                    .h(scaled(29.))
                    .gap(px(2.))
                    .when(pinned, |d| d.child(self.sync_scope(button("repo-sync-scope"), id, o.sync_mine)))
                    .child(pin)
                    .child(
                        button("open-on-github")
                            .icon(icon(IconName::ExternalLink))
                            .tooltip("Open on GitHub")
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                    .child(button("repo-more").icon(icon(IconName::Ellipsis)).tooltip("More").dropdown_menu({
                        let store = self.store.clone();
                        move |menu, _, cx| repo_color::menu_items(menu.label("Colour"), &store, id, &full_name, cx)
                    })),
            )
    }

    /// Which items a pinned repository syncs.
    fn sync_scope(&self, button: Button, id: i64, mine: bool) -> impl IntoElement + use<> {
        let store = self.store.clone();
        button.dropdown_caret(true).label(if mine { "Sync: items that involve me" } else { "Sync: all items" }).dropdown_menu(
            move |menu, _, _| {
                let scope = |label, value| {
                    let store = store.clone();
                    PopupMenuItem::new(label).checked(mine == value).on_click(move |_, _, cx| set_sync_mine(&store, id, value, cx))
                };
                menu.item(scope("All issues and pull requests", false)).item(scope("Only items that involve me", true))
            },
        )
    }
}

impl Render for RepoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.load {
            Load::Loading => super::empty::loading("Loading repository\u{2026}", cx).into_any_element(),
            Load::Ready(None) => super::empty::empty_state(&["Repository not found in the local cache."], cx).into_any_element(),
            Load::Failed(_) => super::empty::empty_state(&["Could not read the local repository cache."], cx).into_any_element(),
            Load::Ready(Some(o)) => {
                bench::ready("repo", window, cx);
                // Only a pinned repository syncs.
                let error = self.problem.as_ref().filter(|_| o.pinned);
                v_flex()
                    .size_full()
                    .child(self.top(o, cx))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(div().id("repo-scroll").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(page(o, error, cx)))
                            .vertical_scrollbar(&self.scroll),
                    )
                    .into_any_element()
            }
        };
        v_flex()
            .key_context("Repo")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::toggle_pin))
            .size_full()
            .child(body)
    }
}

#[cfg(test)]
mod tests;
