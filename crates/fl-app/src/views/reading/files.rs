//! The diff of a pull request: every file in one virtualized list
//! (gpui-component `Diff`), with the review threads and drafts under their
//! lines. The file list (`list`) is drawn by the view around the diff: in the
//! place of the queue, beside the diff in an item's own tab, or over it in a
//! narrow window.
//!
//! Keys (bound in `views::init`, handled by the reading pane): `]` / `[` next
//! and previous file, `v` toggles Viewed on the current file. A viewed file is
//! collapsed to its header; Viewed is local (`pr_viewed_files`) and resets
//! when the head commit changes.
//!
//! Threads (`cards`) get replies (`ReplyThread`) and are resolved or opened
//! again (`ResolveThread`) through the optimistic action queue. A `pr` change
//! reloads them.
//!
//! Inline comments: click or drag line numbers to select lines; the add
//! button at the end of the selection (or Comment in the header) opens a box
//! under the last line. The add button shows only while lines are selected:
//! with a handler set the `Diff` builds one per visible line every frame, which
//! halves the scroll rate. "Add to review" keeps the comment as a draft for
//! the PR (`crate::drafts`, memory only, kept across item switches, as is the
//! text of the open box); the `R` composer sends the drafts with the review
//! (`SubmitReview.comments`).

mod cards;
mod comments;
mod headers;
mod list;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use fl_db::queries::pr;
use fl_types::{Action, IssueId, Page, PageReq, ReviewThread, Scope};
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffEvent, DiffFile, DiffLineRange, DiffMode, DiffState,
};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, ScrollStrategy,
    SharedString, Styled as _, Subscription, UniformListScrollHandle, Window, div,
};

use self::headers::file_header;
use crate::views::Load;
use crate::views::empty::{empty_state, loading};
use crate::bench;
use crate::store::{self, Store};

/// Review threads read per PR; the strip over the diff says when there are more.
const THREAD_LIMIT: u32 = 100;

pub struct FilesTab {
    store: Entity<Store>,
    pr_id: IssueId,
    pub(super) load: Load<()>,
    /// Parsed files in patch order; the file list and the diff share it.
    pub(super) files: Vec<DiffFile>,
    pub(super) viewed: Rc<HashSet<SharedString>>,
    /// The lines the diff shows of each file, by path.
    lines: HashMap<SharedString, ShownLines>,
    /// By file and line.
    threads: Vec<ReviewThread>,
    /// Threads that fold, and are open now.
    unfolded: HashSet<i64>,
    more_threads: bool,
    /// Bumped per thread reload; a read that finishes after a newer one started is dropped.
    threads_generation: u32,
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
    /// The last thread or Viewed error, shown over the diff.
    pub(super) notice: Option<SharedString>,
    _store: Subscription,
    /// Line selection changes of the diff (they show the add button).
    _diff_events: Option<Subscription>,
    _drafts: Subscription,
    list_scroll: UniformListScrollHandle,
    /// In a narrow window: the file list is open over the diff.
    list_open: bool,
}

struct Loaded {
    files: Vec<DiffFile>,
    lines: HashMap<SharedString, ShownLines>,
    viewed: Vec<String>,
    threads: Page<ReviewThread>,
}

/// The lines in a file's hunks: of the old text, and of the new.
type ShownLines = [Vec<Range<u32>>; 2];

/// The kit's `DiffFile` keeps its hunks to itself, so this reads them from
/// the patch. `files`: parsed from it.
fn shown_lines(patch: &str, files: &[DiffFile]) -> HashMap<SharedString, ShownLines> {
    let mut shown: Vec<ShownLines> = Vec::new();
    // A line of a file starts with a space, `+`, `-` or `\`.
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            shown.push(ShownLines::default());
        } else if let (Some(ranges), Some(file)) = (line.strip_prefix("@@ -"), shown.last_mut()) {
            for (side, text) in file.iter_mut().zip(ranges.split(' ')) {
                side.extend(hunk_range(text));
            }
        }
    }
    debug_assert_eq!(shown.len(), files.len());
    files.iter().map(|f| f.path().clone()).zip(shown).collect()
}

/// `+7,3`: lines 7 to 9. Without a count it is one line.
fn hunk_range(text: &str) -> Option<Range<u32>> {
    let (start, count) = text.trim_start_matches('+').split_once(',').unwrap_or((text.trim_start_matches('+'), "1"));
    let start = start.parse::<u32>().ok()?;
    Some(start..start + count.parse::<u32>().ok()?)
}

impl FilesTab {
    pub fn new(store: Entity<Store>, pr_id: IssueId, cx: &mut Context<Self>) -> Self {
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
            lines: HashMap::new(),
            threads: Vec::new(),
            unfolded: HashSet::new(),
            more_threads: false,
            threads_generation: 0,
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
            list_scroll: UniformListScrollHandle::new(),
            list_open: false,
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
                let parse = cx.background_spawn(async move {
                    let files = DiffFile::parse(&patch).map_err(|e| e.to_string())?;
                    Ok::<_, String>((shown_lines(&patch, &files), files))
                });
                let (lines, files) = parse.await?;
                let (viewed, threads) = local.await.map_err(|e| e.to_string())?;
                Ok::<_, String>(Loaded { files, lines, viewed, threads })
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
        let todo = files.iter().position(|f| !viewed.contains(f.path()));
        self.files = files;
        self.viewed = Rc::new(viewed);
        self.lines = loaded.lines;
        self.set_threads(loaded.threads);
        self.diff = Some(diff);
        self.load = Load::Ready(());
        match todo {
            // The diff starts there.
            None | Some(0) => self.current = (!self.files.is_empty()).then_some(0),
            Some(ix) => self.select(ix, cx),
        }
    }

    fn set_threads(&mut self, page: Page<ReviewThread>) {
        self.more_threads = page.next.is_some();
        self.threads = page.items;
        // A thread that GitHub has not confirmed (its id is negative) is the newest.
        self.threads.sort_by_key(|t| (t.path.clone(), t.line, t.id < 0));
    }

    /// Read the threads again (after a reply or resolve, or a sync).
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
                this.set_threads(page);
                cx.notify();
            });
        })
        .detach();
    }

    /// Queue `action`; a rejected action shows its error over the diff.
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

    /// Changed files once the patch is read.
    pub fn file_count(&self) -> Option<usize> {
        matches!(self.load, Load::Ready(())).then_some(self.files.len())
    }

    pub(super) fn list_open(&self) -> bool {
        self.list_open
    }

    /// Close the file list over the diff. Returns whether it was open.
    pub(super) fn close_list(&mut self, cx: &mut Context<Self>) -> bool {
        cx.notify();
        std::mem::take(&mut self.list_open)
    }

    /// Go to file `ix`, in the diff and in the list.
    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(file) = self.files.get(ix) else { return };
        self.current = Some(ix);
        self.list_open = false;
        self.list_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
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
}

impl Render for FilesTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let diff = match (&self.load, &self.diff) {
            (Load::Loading, _) => return loading("Loading the diff\u{2026}", cx).into_any_element(),
            (Load::Failed(e), _) => return empty_state(&["The diff is not available.", e], cx).into_any_element(),
            (Load::Ready(()), _) if self.files.is_empty() => return empty_state(&["No changed files."], cx).into_any_element(),
            (Load::Ready(()), None) => return empty_state(&["No changed files."], cx).into_any_element(),
            (Load::Ready(()), Some(diff)) => diff.clone(),
        };
        bench::diff_shown(&diff, window, cx);
        self.show_text(window, cx);
        let this = cx.entity().downgrade();
        let annotate = {
            let this = this.clone();
            move |annotation: &DiffAnnotation, window: &mut Window, cx: &mut App| -> AnyElement {
                this.update(cx, |this, cx| this.annotation(annotation, window, cx)).unwrap_or_else(|_| div().into_any_element())
            }
        };
        let header = {
            let this = this.clone();
            move |file: &DiffFile, window: &mut Window, cx: &mut App| match this.upgrade() {
                Some(tab) => file_header(&tab, file, window, cx),
                None => div().into_any_element(),
            }
        };
        let add = {
            move |range: &DiffLineRange, window: &mut Window, cx: &mut App| {
                let range = range.clone();
                let _ = this.update(cx, |this, cx| this.open_composer(range, window, cx));
            }
        };
        let selecting = diff.read(cx).selected_lines().is_some();
        let body = Diff::new(&diff)
            .size_full()
            // It fills the pane; the sheet has the edge.
            .border_0()
            .render_header(header)
            .decorations(self.decorations(cx))
            .annotations(self.annotations(cx))
            .render_annotation(annotate)
            .when(selecting, |d| d.on_add_annotation(add));
        v_flex()
            .size_full()
            .children(self.strip(cx))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
