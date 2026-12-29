//! The activity tray: what the user waits for. Closed, its tasks are branches
//! on a line that rises from the avatar (`account_block.rs`). A click on it or
//! `Ctrl+J` opens [`Activity`]: the state of sync in a sentence, every task
//! with what to do about it, and the sources.

use std::time::Duration;

use fl_types::{SourceStatus, SyncSource, SyncStatus};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Context, Div, ElementId, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    Hsla, InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, TestSupportExt as _, Window, actions, div, px,
};

use crate::activity::{self, Row, Sign, State};
use crate::motion;
use crate::parts::{self, BRANCH_ARM, DOT, Floating as _, kbd};
use crate::sync_text;
use crate::sync_watch::{Op, SyncEvent, SyncWatch};
use crate::text::ago;
use crate::theme::{ActivePalette as _, Palette, RADIUS_MD, STEM_LINE, TextScale as _, scaled};
use crate::workspace::SyncNow;

actions!(activity, [Close]);

const CONTEXT: &str = "Activity";

pub fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Close, Some(CONTEXT))]);
}

/// The middle of the avatar, from the left edge of the account block.
pub const STEM: f32 = 22.;
/// A task in the closed tray.
const ROW: f32 = 42.;
/// Where its text starts.
const TEXT: f32 = 55.;
const SIGN: f32 = 16.;
/// The ring of a task that runs.
const RING: f32 = 13.;
const PANEL_WIDTH: f32 = 372.;

/// A ring, `size` wide, with an arc of the accent that turns.
pub fn turning(id: ElementId, size: f32, p: &Palette) -> impl IntoElement + use<> {
    let (stem, accent) = (p.stem, p.accent);
    // It can turn for minutes: 30 frames a second are enough.
    let turn = Animation::new(Duration::from_millis(1100)).repeat().with_max_fps(30.);
    div().size(px(size)).with_animation(id, turn, move |d, t| d.child(parts::ring(size, stem, accent, t, 0.28)))
}

fn sign(row: &Row, p: &Palette) -> Div {
    let icon = |name: IconName, color: Hsla| Icon::new(name).with_size(px(SIGN)).text_color(color).into_any_element();
    let drawing = match row.sign {
        Sign::Waits => parts::ring(9., p.stem, p.accent, 0., 0.).into_any_element(),
        Sign::Runs => turning(row.key.clone().into(), RING, p).into_any_element(),
        Sign::Part(part) => parts::ring(RING, p.stem, p.accent, 0., part).into_any_element(),
        // The animation only asks for frames: each one reads what is left.
        Sign::Undo(left) => parts::ring(RING, p.stem, p.text_muted, 0., left)
            .with_animation(row.key.clone(), Animation::new(Duration::from_secs(1)).repeat().with_max_fps(30.), |ring, _| ring)
            .into_any_element(),
        Sign::Over => icon(IconName::Check, p.open.fg),
        Sign::Refused => icon(IconName::Close, p.closed.fg),
        Sign::Failed => icon(IconName::Close, p.pending.fg),
    };
    h_flex().size(px(SIGN)).flex_none().items_center().justify_center().child(drawing)
}

/// The title of a task over where it happens.
fn words(row: &Row, p: &Palette) -> Div {
    let color = match row.sign {
        Sign::Waits => p.text_muted,
        Sign::Refused => p.closed.fg,
        Sign::Failed => p.pending.fg,
        Sign::Runs | Sign::Part(_) | Sign::Undo(_) | Sign::Over => p.text,
    };
    v_flex()
        .flex_1()
        .min_w_0()
        .child(div().w_full().truncate().text_secondary().font_weight(FontWeight::MEDIUM).text_color(color).child(row.title.clone()))
        .when(!row.place.is_empty(), |d| {
            d.child(div().w_full().truncate().text_small().text_color(p.text_muted).child(row.place.clone()))
        })
}

/// What a screen reader says about a task.
fn label(row: &Row) -> String {
    if row.place.is_empty() { row.title.clone() } else { format!("{}, {}", row.title, row.place) }
}

/// The closed tray: at most three tasks and how many more there are, the most
/// urgent one next to the avatar below. `None` when there is nothing to show.
pub fn closed(rows: &[Row], p: &Palette) -> Option<impl motion::Hoverable + use<>> {
    if rows.is_empty() {
        return None;
    }
    // "1 more" would take the room of the fourth.
    let shown = if rows.len() == 4 { 4 } else { rows.len().min(3) };
    let more = rows.len() - shown;
    let line = |top| div().absolute().left(px(STEM - STEM_LINE / 2.)).w(px(STEM_LINE)).bg(p.stem).top(scaled(top)).bottom_0();
    let count = (more > 0).then(|| {
        h_flex()
            .id("tray-more")
            .test_support()
            .aria_label(format!("{more} more"))
            .relative()
            .h(scaled(24.))
            .pl(px(TEXT))
            .items_center()
            .text_small()
            .text_color(p.text_muted)
            .child(line(12.))
            .child(format!("{more} more"))
    });
    let branches = rows[..shown].iter().enumerate().rev().map(|(ix, row)| {
        let color = match row.sign {
            Sign::Runs | Sign::Part(_) => p.accent,
            Sign::Refused => p.closed.fg,
            Sign::Failed => p.pending.fg,
            Sign::Undo(_) | Sign::Over | Sign::Waits => p.stem,
        };
        let top = ix + 1 == shown && more == 0;
        let [bend, _] = parts::branch_end(STEM, STEM + BRANCH_ARM, scaled(ROW / 2.), color);
        h_flex()
            .id(("tray-task", ix))
            .test_support()
            .aria_label(label(row))
            .relative()
            .h(scaled(ROW))
            .pl(px(TEXT))
            .items_center()
            .child(if top { line(ROW / 2. + BRANCH_ARM) } else { line(0.) })
            .child(bend)
            .child(sign(row, p).absolute().left(px(TEXT - 21.)).top_1_2().mt(px(-SIGN / 2.)))
            .child(words(row, p))
    });
    let tray = v_flex().id("tray").w_full().rounded(RADIUS_MD).cursor_pointer().role(Role::Button).aria_label("Activity");
    Some(tray.test_support().children(count).children(branches))
}

pub struct ActivityClosed;

impl EventEmitter<ActivityClosed> for Activity {}

/// The opened tray.
pub struct Activity {
    watch: Entity<SyncWatch>,
    focus: FocusHandle,
    /// The sources are unfolded.
    sources: bool,
    _tick: Task<()>,
    _changes: Subscription,
}

impl Activity {
    pub fn new(watch: Entity<SyncWatch>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let changes = cx.observe(&watch, |_, _, cx| cx.notify());
        // The watch redraws once a minute; an age in seconds needs more.
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let redraw = this.update(cx, |this, cx| {
                    if this.shows_seconds(cx) {
                        cx.notify();
                    }
                });
                if redraw.is_err() {
                    return;
                }
            }
        });
        Self { watch, focus, sources: false, _tick: tick, _changes: changes }
    }

    fn shows_seconds(&self, cx: &App) -> bool {
        let watch = self.watch.read(cx);
        let synced = watch.status.iter().flat_map(|s| &s.sources).filter_map(|s| s.last_synced_at);
        let ended = watch.rows(cx).1.into_iter().filter_map(|r| r.ended_at);
        // The last redraw takes "59 s" to "1 min"; a late tick can miss a second.
        synced.chain(ended).any(|at| fl_sync::now() - at <= 61)
    }

    fn run(&self, op: Op, cx: &mut Context<Self>) {
        self.watch.update(cx, |watch, cx| watch.run(op, cx));
    }

    fn header(&self, state: &State, cx: &mut Context<Self>) -> Div {
        let p = *cx.palette();
        let button = if *state == State::SignedOut {
            text_button("activity-sign-in", "Sign in", p.accent_text, cx)
                .on_click(cx.listener(|this, _, _, cx| this.watch.update(cx, |_, cx| cx.emit(SyncEvent::SignIn))))
        } else {
            text_button("activity-sync", "Sync now", p.text_muted, cx)
                .child(kbd("F5", cx))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(SyncNow), cx))
        };
        let sentence = state.sentence();
        let title = div().id("activity-state").test_support().aria_label(sentence.clone()).flex_1().min_w_0().truncate();
        h_flex()
            .h(scaled(40.))
            .flex_none()
            .pl(px(12.))
            .pr(px(4.))
            .gap(px(6.))
            .items_center()
            .child(title.text_body().font_weight(FontWeight::SEMIBOLD).text_color(p.text_strong).child(sentence))
            .child(button)
    }

    /// A task of now, with its buttons.
    fn task(&self, ix: usize, row: &Row, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let refused = (row.sign == Sign::Refused).then(|| {
            let (again, discard) = (row.ids.clone(), row.ids.clone());
            h_flex()
                .pl(px(30.))
                .gap(px(2.))
                .child(
                    text_button(("task-retry", ix), "Try again", p.accent_text, cx)
                        .on_click(cx.listener(move |this, _, _, cx| this.run(Op::Retry(again.clone()), cx))),
                )
                .child(
                    text_button(("task-discard", ix), "Discard", p.text_muted, cx)
                        .on_click(cx.listener(move |this, _, _, cx| this.run(Op::Discard(discard.clone()), cx))),
                )
        });
        // Nothing of it was sent.
        let back = match row.undo {
            Some(id) => Some(
                text_button(("task-undo", ix), "Undo", p.text_muted, cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.watch.update(cx, |watch, cx| watch.undo(id, cx)))),
            ),
            None => (row.sign == Sign::Waits && !row.ids.is_empty()).then(|| {
                let ids = row.ids.clone();
                text_button(("task-cancel", ix), "Cancel", p.text_muted, cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.watch.update(cx, |watch, cx| watch.cancel(ids.clone(), cx))))
            }),
        };
        v_flex()
            .id(("task", ix))
            .test_support()
            .aria_label(label(row))
            .child(
                h_flex()
                    .min_h(scaled(44.))
                    .pl(px(12.))
                    .pr(px(if back.is_some() { 4. } else { 12. }))
                    .gap(px(11.))
                    .items_center()
                    .child(sign(row, &p))
                    .child(words(row, &p))
                    .children(back)
                    .when(row.ended_at.is_some(), |d| d.child(div().text_small().text_color(p.text_muted).child("now"))),
            )
            .children(row.reason.clone().map(|why| reason(("task-reason", ix), why, &p).pl(px(39.))))
            .children(refused)
    }

    /// The last tasks that are over.
    fn earlier(rows: &[Row], p: &Palette) -> Option<Div> {
        let now = fl_sync::now();
        let lines = rows.iter().enumerate().map(|(ix, row)| {
            h_flex()
                .id(("task-earlier", ix))
                .test_support()
                .aria_label(label(row))
                .h(scaled(32.))
                .px(px(12.))
                .gap(px(11.))
                .items_center()
                .text_color(p.text_muted)
                .child(sign(row, p))
                .child(div().flex_none().text_secondary().text_color(p.text_read).child(row.title.clone()))
                .child(div().flex_1().min_w_0().truncate().text_small().child(row.place.clone()))
                .children(row.ended_at.map(|at| div().flex_none().text_small().child(ago(now - at))))
        });
        (!rows.is_empty()).then(|| v_flex().child(heading("Earlier", p)).children(lines))
    }

    fn source_list(&self, status: &SyncStatus, cx: &mut Context<Self>) -> Div {
        let p = *cx.palette();
        let (open, now) = (self.sources, fl_sync::now());
        let failed = status.sources.iter().filter(|s| s.error.is_some()).count();
        let summary = div().flex_none().text_small();
        let summary = match failed {
            0 => summary.text_color(p.text_muted).child(ages(&status.sources, now)),
            n => summary.text_color(p.pending.fg).child(format!("{n} not synced")),
        };
        let names = match status.repos_pinned {
            0 => "Inbox, searches".to_owned(),
            1 => "Inbox, searches, 1 repository".to_owned(),
            n => format!("Inbox, searches, {n} repositories"),
        };
        let fold = h_flex()
            .id("activity-sources")
            .test_support()
            .role(Role::Button)
            .aria_expanded(open)
            .h(scaled(36.))
            .mt(px(6.))
            .pl(px(12.))
            .pr(px(10.))
            .gap(px(11.))
            .items_center()
            .rounded(RADIUS_MD)
            .cursor_pointer()
            .text_secondary()
            .text_color(p.text_read)
            .hover(|s| s.bg(p.highlight))
            .child(div().flex_1().min_w_0().truncate().child(names))
            .child(summary)
            .child(
                Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .with_size(px(SIGN))
                    .text_color(p.text_muted),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.sources = !this.sources;
                cx.notify();
            }));
        let list: Vec<AnyElement> = match open {
            true => status.sources.iter().enumerate().map(|(ix, s)| source_row(ix, s, now, cx).into_any_element()).collect(),
            false => Vec::new(),
        };
        v_flex().child(fold).children(list)
    }
}

/// A quiet button of text in the panel.
fn text_button(id: impl Into<ElementId>, label: &'static str, color: Hsla, cx: &App) -> Button {
    let p = cx.palette();
    let style = ButtonCustomVariant::new(cx).foreground(color).hover(p.highlight).active(p.highlight);
    Button::new(id).small().custom(style).label(label)
}

fn heading(text: &'static str, p: &Palette) -> Div {
    div().px(px(12.)).pt(px(8.)).pb(px(2.)).text_label().text_color(p.text_muted).child(text)
}

/// Why something did not work, over as many lines as it takes.
fn reason(id: (&'static str, usize), why: String, p: &Palette) -> impl Styled + IntoElement + use<> {
    div().id(id).test_support().aria_label(why.clone()).pr(px(12.)).pb(px(4.)).text_secondary().text_color(p.text_body).child(why)
}

/// How long ago the sources synced, the youngest and the oldest. The lists of
/// repositories and Explore have a slower rhythm and do not count.
fn ages(sources: &[SourceStatus], now: i64) -> String {
    let at = sources
        .iter()
        .filter(|s| !matches!(s.source, SyncSource::RepoList | SyncSource::Explore))
        .filter_map(|s| s.last_synced_at);
    let Some((old, young)) = at.fold(None, |span: Option<(i64, i64)>, at| Some(span.map_or((at, at), |(a, b)| (a.min(at), b.max(at)))))
    else {
        return "Not yet".into();
    };
    let (young, old) = (ago(now - young), ago(now - old));
    if young == old { format!("{old} ago") } else { format!("{young} to {old} ago") }
}

fn source_row(ix: usize, s: &SourceStatus, now: i64, cx: &App) -> impl IntoElement + use<> {
    let p = cx.palette();
    let mark = match &s.source {
        SyncSource::Repo { name, .. } => crate::repo_color::dot(name, cx),
        _ => parts::dot(DOT, p.stem),
    };
    let age = match (&s.error, s.last_synced_at) {
        (Some(_), _) => "Not synced".to_owned(),
        (None, Some(at)) => format!("{} ago", ago(now - at)),
        (None, None) if s.running => "Syncing…".to_owned(),
        (None, None) => "Waiting".to_owned(),
    };
    let name = activity::name(&s.source).to_owned();
    let color = if s.error.is_some() { p.pending.fg } else { p.text_muted };
    v_flex()
        .id(("activity-source", ix))
        .test_support()
        .aria_label(format!("{name}, {age}"))
        .child(
            h_flex()
                .h(scaled(28.))
                .pl(px(16.))
                .pr(px(12.))
                .gap(px(14.))
                .items_center()
                .text_secondary()
                .text_color(p.text_read)
                .child(mark)
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(div().flex_none().text_small().text_color(color).child(age)),
        )
        .children(s.error.as_ref().map(|e| reason(("activity-source-reason", ix), sync_text::source_problem(&s.source, e), p).pl(px(37.))))
}

impl Focusable for Activity {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Activity {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let watch = self.watch.read(cx);
        let state = watch.state(cx);
        let (rows, earlier) = watch.rows(cx);
        let status = watch.status.clone();
        let accounts = watch.other_problems();
        let why = status.as_ref().and_then(|s| s.error.clone().or_else(|| s.problem.as_ref().map(sync_text::problem)));
        let header = self.header(&state, cx);
        let tasks: Vec<AnyElement> = rows.iter().enumerate().map(|(ix, row)| self.task(ix, row, cx).into_any_element()).collect();
        let accounts = accounts.into_iter().enumerate().map(|(ix, (login, problem))| {
            v_flex()
                .pt(px(4.))
                .child(div().px(px(12.)).text_secondary().font_weight(FontWeight::MEDIUM).text_color(p.pending.fg).child(login))
                .child(reason(("activity-account", ix), problem.into(), &p).pl(px(12.)))
        });
        let body = v_flex()
            .id("activity-body")
            .min_h_0()
            .overflow_y_scroll()
            .children(why.map(|why| reason(("activity-why", 0), why, &p).pl(px(12.))))
            .children(tasks)
            .children(accounts)
            .children(Self::earlier(&earlier, &p))
            .children(status.map(|s| self.source_list(&s, cx)));
        v_flex()
            .id("activity")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .test_support()
            .on_action(cx.listener(|_, _: &Close, _, cx| cx.emit(ActivityClosed)))
            .w(px(PANEL_WIDTH))
            .min_h_0()
            .p(px(6.))
            .floating(&p)
            .child(header)
            .child(body)
    }
}

/// `text` over the tray and the line: what a click does.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui_kit::AnyView + 'static {
    let text = text.into();
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

#[cfg(test)]
mod tests;
