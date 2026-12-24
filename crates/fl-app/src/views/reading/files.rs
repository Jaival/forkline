//! Files tab of a pull request: the Review desk (mockup D). Changed files
//! with their Viewed state on the left, the whole diff in the centre
//! (gpui-component `Diff`, one virtualized list for all files), review threads
//! and checks in a right rail.
//!
//! Keys (bound in `views::init`, handled by the reading pane): `]` / `[` next
//! and previous file, `v` toggles Viewed on the current file. A viewed file is
//! collapsed to its header; Viewed is local (`pr_viewed_files`) and resets
//! when the head commit changes.
//!
//! Rail cards reply to a thread (`ReplyThread`) and resolve / unresolve it
//! (`ResolveThread`) through the optimistic action queue. A `pr` change
//! reloads the threads and keeps the card order.
//!
//! Inline comments: click or drag line numbers to select lines; the add
//! button at the end of the selection (or toolbar Comment) opens a box under
//! the last line. The add button shows only while lines are selected: with
//! a handler set the `Diff` builds one per visible line every frame, which
//! halves the scroll rate. "Add to
//! review" keeps the comment as a draft for the PR (`crate::drafts`, memory
//! only, kept across item switches); the `R` composer sends the drafts with
//! the review (`SubmitReview.comments`).

mod comments;
mod list;

use std::collections::HashSet;
use std::rc::Rc;

use fl_db::queries::pr;
use fl_types::{Action, IssueId, PageReq, PrCheck, ReviewThread, Scope};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffEvent, DiffFile, DiffLineRange, DiffMode, DiffState,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription,
    Window, div, px,
};

use self::comments::annotation_element;
use crate::views::{Load, empty_state};
use crate::theme::ActivePalette as _;
use crate::bench;
use crate::store::{self, Store};
use crate::theme::{TextScale as _, scaled};

/// Review threads read per PR; the rail says when there are more.
const THREAD_LIMIT: u32 = 100;

pub struct FilesTab {
    store: Entity<Store>,
    pr_id: IssueId,
    pub(super) load: Load<()>,
    /// Parsed files in patch order; the file list and the diff share it.
    pub(super) files: Vec<DiffFile>,
    pub(super) viewed: Rc<HashSet<SharedString>>,
    threads: Vec<ReviewThread>,
    more_threads: bool,
    /// Bumped per thread reload; a read that finishes after a newer one started is dropped.
    threads_generation: u32,
    checks: Vec<PrCheck>,
    /// Index in `files` of the file `]`, `[` and `v` act on.
    pub(super) current: Option<usize>,
    pub(super) diff: Option<Entity<DiffState>>,
    /// The open thread reply: the thread id and its box.
    pub(super) reply: Option<(i64, Entity<TextareaState>)>,
    _reply_subscription: Option<Subscription>,
    /// Focus before Reply; it returns there when the box closes.
    return_focus: super::ReturnFocus,
    /// The open inline comment box: its range and text.
    pub(super) composer: Option<(DiffLineRange, Entity<TextareaState>)>,
    _composer_subscription: Option<Subscription>,
    /// The last thread or Viewed error, shown in the rail.
    pub(super) notice: Option<SharedString>,
    _store: Subscription,
    /// Line selection changes of the diff (they show the add button).
    _diff_events: Option<Subscription>,
    _drafts: Subscription,
}

struct Loaded {
    files: Vec<DiffFile>,
    viewed: Vec<String>,
    threads: Vec<ReviewThread>,
    more_threads: bool,
}

impl FilesTab {
    pub fn new(store: Entity<Store>, pr_id: IssueId, checks: Vec<PrCheck>, cx: &mut Context<Self>) -> Self {
        let subscription = store::on_change(cx, &store, Scope::PR, |this: &mut Self, cx| {
            if matches!(this.load, Load::Ready(())) {
                this.reload_threads(cx);
            }
        });
        let drafts = store.read(cx).drafts().clone();
        let drafts = cx.observe(&drafts, |_, _, cx| cx.notify());
        let this = Self {
            store,
            pr_id,
            load: Load::Loading,
            files: Vec::new(),
            viewed: Rc::default(),
            threads: Vec::new(),
            more_threads: false,
            threads_generation: 0,
            checks,
            current: None,
            diff: None,
            reply: None,
            _reply_subscription: None,
            return_focus: super::ReturnFocus::default(),
            composer: None,
            _composer_subscription: None,
            notice: None,
            _store: subscription,
            _diff_events: None,
            _drafts: drafts,
        };
        this.start_load(cx);
        this
    }

    fn start_load(&self, cx: &mut Context<Self>) {
        let pr_id = self.pr_id;
        let store = self.store.read(cx);
        let patch = store.diff_patch(cx, pr_id);
        let local = store.read(cx, move |c| {
            let threads = pr::threads(c, pr_id, PageReq { offset: 0, limit: THREAD_LIMIT })?;
            Ok((pr::viewed_paths(c, pr_id)?, threads))
        });
        cx.spawn(async move |this, cx| {
            let loaded = async {
                let (_, patch) = patch.await?;
                let parse = cx.background_spawn(async move { DiffFile::parse(&patch).map_err(|e| e.to_string()) });
                let files = parse.await?;
                let (viewed, threads) = local.await.map_err(|e| e.to_string())?;
                Ok::<_, String>(Loaded { files, viewed, more_threads: threads.next.is_some(), threads: threads.items })
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                match loaded {
                    Ok(loaded) => this.install(loaded, cx),
                    Err(e) => this.load = Load::Failed(e.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install(&mut self, loaded: Loaded, cx: &mut Context<Self>) {
        let viewed: HashSet<SharedString> = loaded.viewed.into_iter().map(SharedString::from).collect();
        let files = loaded.files;
        let collapsed: Vec<SharedString> = files.iter().map(|f| f.path().clone()).filter(|p| viewed.contains(p)).collect();
        let diff = cx.new(|cx| {
            let mut state = DiffState::new(files.clone(), cx);
            for path in &collapsed {
                state.set_file_collapsed(path, true, cx);
            }
            state
        });
        self._diff_events = Some(cx.subscribe(&diff, |_, _, ev: &DiffEvent, cx| {
            if matches!(ev, DiffEvent::SelectionChanged(_) | DiffEvent::SelectionEnded(_)) {
                cx.notify();
            }
        }));
        self.current = files.iter().position(|f| !viewed.contains(f.path())).or((!files.is_empty()).then_some(0));
        self.files = files;
        self.viewed = Rc::new(viewed);
        self.threads = loaded.threads;
        // Open threads first; then by path and line.
        self.threads.sort_by_key(|t| (t.is_resolved, t.path.clone(), t.line));
        self.more_threads = loaded.more_threads;
        self.diff = Some(diff);
        self.load = Load::Ready(());
    }

    /// Read the threads again (after a reply or resolve, or a sync). Cards
    /// keep their place; new threads go last.
    fn reload_threads(&mut self, cx: &mut Context<Self>) {
        self.threads_generation += 1;
        let generation = self.threads_generation;
        let pr_id = self.pr_id;
        let task = self.store
            .read(cx)
            .read(cx, move |c| pr::threads(c, pr_id, PageReq { offset: 0, limit: THREAD_LIMIT }));
        cx.spawn(async move |this, cx| {
            let Ok(page) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.threads_generation != generation {
                    return;
                }
                let old: Vec<i64> = this.threads.iter().map(|t| t.id).collect();
                let mut threads = page.items;
                threads.sort_by_key(|t| {
                    (old.iter().position(|id| *id == t.id).unwrap_or(usize::MAX), t.is_resolved, t.path.clone(), t.line)
                });
                this.threads = threads;
                this.more_threads = page.next.is_some();
                cx.notify();
            });
        })
        .detach();
    }

    /// Queue `action`; a rejected action shows its error in the rail.
    fn enqueue(&mut self, action: Action, cx: &mut Context<Self>) {
        self.notice = None;
        let store = self.store.read(cx);
        let engine = store.sync().clone();
        let task = store.try_run(cx, async move { engine.enqueue(action).await });
        cx.spawn(async move |this, cx| {
            let Err(error) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(error.into());
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_checks(&mut self, checks: Vec<PrCheck>, cx: &mut Context<Self>) {
        self.checks = checks;
        cx.notify();
    }

    /// Changed files once the patch is read.
    pub fn file_count(&self) -> Option<usize> {
        matches!(self.load, Load::Ready(())).then_some(self.files.len())
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(file) = self.files.get(ix) else { return };
        self.current = Some(ix);
        let path = file.path().clone();
        if let Some(diff) = &self.diff {
            diff.update(cx, |diff, cx| diff.scroll_to_file(&path, cx));
        }
        cx.notify();
    }

    /// `]` / `[`: the next or previous file, wrapping.
    pub fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let n = self.files.len();
        if n == 0 {
            return;
        }
        let ix = match (self.current, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(ix), true) => (ix + 1) % n,
            (Some(ix), false) => (ix + n - 1) % n,
        };
        self.select(ix, cx);
    }

    /// `v`: toggle Viewed on the current file. Marking a file viewed collapses
    /// it and moves on to the next file not viewed yet.
    pub fn toggle_current(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.current else { return };
        let path = self.files[ix].path().clone();
        let viewed = !self.viewed.contains(&path);
        self.set_viewed(path, viewed, cx);
        if viewed {
            let n = self.files.len();
            if let Some(next) = (1..n).map(|d| (ix + d) % n).find(|i| !self.viewed.contains(self.files[*i].path())) {
                self.select(next, cx);
            }
        }
    }

    fn set_viewed(&mut self, path: SharedString, viewed: bool, cx: &mut Context<Self>) {
        self.notice = None;
        let set = Rc::make_mut(&mut self.viewed);
        if viewed { set.insert(path.clone()) } else { set.remove(&path) };
        if let Some(diff) = &self.diff {
            diff.update(cx, |diff, cx| diff.set_file_collapsed(&path, viewed, cx));
        }
        cx.notify();
        let store = self.store.read(cx);
        // A bench run leaves its database as it found it.
        if store.read_only() {
            return;
        }
        let (db, pr_id) = (store.db().clone(), self.pr_id);
        let write = cx.background_spawn({
            let path = path.clone();
            async move { db.write(|c| pr::set_viewed(c, pr_id, &path, viewed)) }
        });
        cx.spawn(async move |this, cx| {
            if let Err(e) = write.await {
                // Show the state the database holds.
                let _ = this.update(cx, |this, cx| {
                    this.notice = Some(format!("Cannot save Viewed: {e}").into());
                    let set = Rc::make_mut(&mut this.viewed);
                    if viewed { set.remove(&path) } else { set.insert(path.clone()) };
                    if let Some(diff) = &this.diff {
                        diff.update(cx, |diff, cx| diff.set_file_collapsed(&path, !viewed, cx));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn toggle_mode(&mut self, cx: &mut Context<Self>) {
        let Some(diff) = &self.diff else { return };
        diff.update(cx, |diff, cx| {
            let mode = if diff.mode() == DiffMode::Unified { DiffMode::Split } else { DiffMode::Unified };
            diff.set_mode(mode, cx);
        });
    }

    fn toolbar(&self, cx: &Context<Self>) -> AnyElement {
        let theme = *cx.palette();
        let current = self.current.and_then(|ix| self.files.get(ix));
        let is_viewed = current.is_some_and(|f| self.viewed.contains(f.path()));
        let split = self.diff.as_ref().is_some_and(|d| d.read(cx).mode() == DiffMode::Split);
        h_flex()
            .flex_none()
            .h(scaled(32.))
            .px(px(10.))
            .gap(px(8.))
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_small()
                    .font_family(cx.theme().mono_font_family.clone())
                    .children(current.map(|f| f.path().clone())),
            )
            .child(div().flex_none().text_small().text_color(theme.text_muted).child("[ ] file"))
            .child(
                Button::new("files-comment")
                    .xsmall()
                    .ghost()
                    .label("Comment")
                    .disabled(self.diff.as_ref().is_none_or(|d| d.read(cx).selected_lines().is_none()))
                    .on_click(cx.listener(|this, _, window, cx| this.comment_on_selection(window, cx))),
            )
            .child(
                Button::new("files-mode")
                    .xsmall()
                    .ghost()
                    .label(if split { "Split" } else { "Unified" })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_mode(cx))),
            )
            .child(
                Button::new("files-viewed")
                    .xsmall()
                    .outline()
                    .selected(is_viewed)
                    .when(is_viewed, |b| b.icon(IconName::Check))
                    .label("Viewed")
                    .child(div().text_small().text_color(theme.text_muted).child("V"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_current(cx))),
            )
            .into_any_element()
    }
}

impl Render for FilesTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let diff = match (&self.load, &self.diff) {
            (Load::Loading, _) => return empty_state(&["Loading the diff\u{2026}"], cx).into_any_element(),
            (Load::Failed(e), _) => return empty_state(&["The diff is not available.", e], cx).into_any_element(),
            (Load::Ready(()), _) if self.files.is_empty() => return empty_state(&["No changed files."], cx).into_any_element(),
            (Load::Ready(()), None) => return empty_state(&["No changed files."], cx).into_any_element(),
            (Load::Ready(()), Some(diff)) => diff.clone(),
        };
        bench::diff_shown(&diff, window, cx);
        let viewed = self.viewed.clone();
        let this = cx.entity().downgrade();
        let annotate = {
            let this = this.clone();
            move |annotation: &DiffAnnotation, _: &mut Window, cx: &mut App| -> AnyElement {
                let Some(tab) = this.upgrade() else { return div().into_any_element() };
                annotation_element(&tab, annotation, cx)
            }
        };
        let add = {
            let this = this.clone();
            move |range: &DiffLineRange, window: &mut Window, cx: &mut App| {
                let range = range.clone();
                let _ = this.update(cx, |this, cx| this.open_composer(range, window, cx));
            }
        };
        let selecting = diff.read(cx).selected_lines().is_some();
        let body = Diff::new(&diff)
            .size_full()
            .decorations(self.decorations(cx))
            .annotations(self.annotations(cx))
            .render_annotation(annotate)
            .when(selecting, |d| d.on_add_annotation(add))
            .render_header_suffix(move |file, _, cx| {
                let path = file.path().clone();
                let on = viewed.contains(&path);
                let this = this.clone();
                Button::new(SharedString::from(format!("files-viewed-{path}")))
                    .xsmall()
                    .ghost()
                    .selected(on)
                    .when(on, |b| b.icon(IconName::Check))
                    .label("Viewed")
                    .text_color(cx.palette().text_muted)
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.set_viewed(path.clone(), !on, cx));
                    })
            });
        h_flex()
            .size_full()
            .child(self.file_list(cx))
            .child(v_flex().flex_1().min_w_0().h_full().child(self.toolbar(cx)).child(div().flex_1().min_h_0().child(body)))
            .child(self.rail(cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
