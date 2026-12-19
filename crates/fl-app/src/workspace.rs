//! The main window: title bar, sidebar or rail, active view, footer.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use fl_db::queries::{inbox, issue, layout, repo, views};
use fl_types::{QueueKind, RepoSummary, Scope};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{ActiveTheme as _, ThemeMode, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyView, App, AppContext as _, Context, ElementId, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyBinding, MouseButton, NavigationDirection, ParentElement as _, Pixels, PromptLevel, Render, SharedString,
    Styled as _, Subscription, Task, TestSupportExt as _, Window, actions, deferred, div, px,
};

use crate::appearance::{Appearance, AppearanceEvent};
use crate::merge_batch::{MergeBatch, MergeBatchEvent};
use crate::drafts;
use crate::footer::{Footer, FooterEvent};
use crate::palette::{Palette, PaletteEvent, Run};
use crate::recents::{RecentItem, Recents, RecentsEvent};
use crate::{motion, rail, sidebar, titlebar, views as app_views};
use crate::signin::{SignIn, SignInEvent};
use crate::accounts::Accounts;
use crate::store::{self, Store};
use crate::theme::{ActivePalette as _, RAIL_WIDTH, SIDEBAR_WIDTH};
use crate::view_ref::ViewRef;
use crate::theme::TextScale as _;

actions!(
    forkline,
    [
        ToggleTheme,
        OpenPalette,
        OpenSignIn,
        SignOut,
        RemoveAccount,
        OpenAppearance,
        ToggleSidebar,
        GoBack,
        GoForward,
        OpenRecents,
        OpenRecentsPrev,
    ]
);

// The font size (`fonts::SIZES`): Ctrl+= / Ctrl+- / Ctrl+0.
actions!(forkline, [IncreaseFontSize, DecreaseFontSize, ResetFontSize]);

// The active view changed state the saved nav holds (e.g. a queue went flat).
actions!(forkline, [SaveLayout]);

// Palette: flip the "Open Home on launch" setting.
actions!(forkline, [ToggleOpenHome]);

/// Ask the workspace to show a view, so child views need no workspace handle.
#[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
#[action(namespace = forkline, no_json)]
pub struct OpenView(pub ViewRef);

/// Go to a kind of view: reuse a cached view of that kind (keeping its query
/// or repo filter), else open `0`. The sidebar/rail and the palette's "Go to" use it.
#[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
#[action(namespace = forkline, no_json)]
pub struct GoTo(pub ViewRef);

/// The active view now shows `0` (e.g. the Search view ran a new query).
/// Records it so titles, recents, and saved nav follow.
#[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
#[action(namespace = forkline, no_json)]
pub struct SetViewRef(pub ViewRef);

/// Show the "Merge all green" dialog for these PRs (Home's "Waiting on me"
/// header sends it).
#[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
#[action(namespace = forkline, no_json)]
pub struct OpenMergeBatch(pub Vec<fl_types::IssueId>);

/// Settings key of the saved active view.
const NAV_KEY: &str = "gpui_nav";
const SAVE_DELAY: Duration = Duration::from_secs(2);
/// Settings key of the sidebar state: `"closed"` shows the icon rail.
pub(crate) const SIDEBAR_KEY: &str = "sidebar";
/// A window below this width (px) shows the icon rail in place of the sidebar.
const NARROW: f32 = 1000.;
const MAX_CACHE: usize = 16;
const MAX_HISTORY: usize = 64;
const MAX_RECENTS: usize = 12;

/// Navigation context published by the workspace for child views (such as the
/// standalone reading pane's back breadcrumb).
#[derive(Clone, Default)]
pub struct NavContext {
    pub back_label: Option<SharedString>,
}

impl gpui_kit::Global for NavContext {}

#[derive(serde::Serialize, serde::Deserialize)]
struct SavedNav {
    view: ViewRef,
    #[serde(default)]
    flat: bool,
}

/// One cached view in tab-free mode: keeps scroll, filter, and reading state
/// across recent switches without drawing a tab strip.
struct CachedView {
    view_ref: ViewRef,
    view: AnyView,
    focus: FocusHandle,
    repo_name: Option<String>,
    item: Option<issue::TabLabel>,
}

impl CachedView {
    fn title(&self) -> SharedString {
        match &self.item {
            Some(item) => format!("#{} {}", item.number, item.title).into(),
            None => self.view_ref.title_with(self.repo_name.as_deref()),
        }
    }

    fn reload_labels(&mut self, store: &Entity<Store>, cx: &App) {
        let (repo_name, item) = resolve_labels(store, &self.view_ref, cx);
        self.repo_name = repo_name;
        self.item = item;
    }
}

fn resolve_labels(store: &Entity<Store>, view_ref: &ViewRef, cx: &App) -> (Option<String>, Option<issue::TabLabel>) {
    let db = store.read(cx).db();
    let repo_name = view_ref.repo_id().and_then(|id| db.read(|c| repo::full_name(c, id)).ok().flatten());
    let item = match *view_ref {
        ViewRef::Pr { id } | ViewRef::Issue { id } => db.read(|c| issue::tab_label(c, id)).ok().flatten(),
        _ => None,
    };
    (repo_name, item)
}

/// Tab-free workspace navigation: one active view, an LRU view cache, back/forward
/// history, and an MRU list for the `Ctrl+Tab` switcher.
struct SingleNav {
    store: Entity<Store>,
    cache: Vec<CachedView>,
    active: ViewRef,
    history: Vec<ViewRef>,
    history_ix: usize,
    recents: Vec<ViewRef>,
}

impl SingleNav {
    fn new(store: Entity<Store>, initial: ViewRef, flat: bool, window: &mut Window, cx: &mut App) -> Self {
        let built = app_views::build(&store, &initial, flat, window, cx);
        let (repo_name, item) = resolve_labels(&store, &initial, cx);
        let entry = CachedView {
            view_ref: initial.clone(),
            view: built.view,
            focus: built.focus,
            repo_name,
            item,
        };
        Self {
            store,
            cache: vec![entry],
            active: initial.clone(),
            history: vec![initial.clone()],
            history_ix: 0,
            recents: vec![initial],
        }
    }

    fn ensure(&mut self, view_ref: &ViewRef, flat: bool, window: &mut Window, cx: &mut App) -> usize {
        if let Some(ix) = self.cache.iter().position(|c| &c.view_ref == view_ref) {
            return ix;
        }
        let built = app_views::build(&self.store, view_ref, flat, window, cx);
        let (repo_name, item) = resolve_labels(&self.store, view_ref, cx);
        self.cache.push(CachedView {
            view_ref: view_ref.clone(),
            view: built.view,
            focus: built.focus,
            repo_name,
            item,
        });
        if self.cache.len() > MAX_CACHE {
            // Evict the cached view farthest back (or absent) in MRU order,
            // never evicting the newly added view, the active view, or a view
            // with an open reply box.
            let victim = self
                .cache
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    &c.view_ref != view_ref
                        && c.view_ref != self.active
                        && !app_views::has_open_reply(&c.view, cx)
                })
                .max_by_key(|(_, c)| {
                    self.recents.iter().position(|r| r == &c.view_ref).unwrap_or(usize::MAX)
                })
                .map(|(i, _)| i);
            if let Some(i) = victim {
                let evicted = self.cache.remove(i);
                app_views::flush(&evicted.view, cx);
            }
        }
        self.cache.iter().position(|c| &c.view_ref == view_ref).expect("just inserted")
    }

    fn touch_recent(&mut self, view_ref: &ViewRef) {
        self.recents.retain(|r| r != view_ref);
        self.recents.insert(0, view_ref.clone());
        self.recents.truncate(MAX_RECENTS);
    }

    fn open(&mut self, view_ref: ViewRef, window: &mut Window, cx: &mut App) -> FocusHandle {
        let ix = self.ensure(&view_ref, false, window, cx);
        if self.history.get(self.history_ix) != Some(&view_ref) {
            self.history.truncate(self.history_ix + 1);
            self.history.push(view_ref.clone());
            if self.history.len() > MAX_HISTORY {
                self.history.remove(0);
            }
            self.history_ix = self.history.len() - 1;
        }
        self.touch_recent(&view_ref);
        self.active = view_ref;
        self.cache[ix].focus.clone()
    }

    fn go_to(&mut self, view_ref: ViewRef, window: &mut Window, cx: &mut App) -> (FocusHandle, AnyView) {
        let target = self
            .recents
            .iter()
            .find(|r| r.same_kind(&view_ref) && self.cache.iter().any(|c| &c.view_ref == *r))
            .cloned()
            .unwrap_or(view_ref);
        let focus = self.open(target, window, cx);
        let view = self.active_entry().view.clone();
        (focus, view)
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut App) -> Option<FocusHandle> {
        if self.history_ix == 0 {
            return None;
        }
        self.history_ix -= 1;
        let target = self.history[self.history_ix].clone();
        let ix = self.ensure(&target, false, window, cx);
        self.touch_recent(&target);
        self.active = target;
        Some(self.cache[ix].focus.clone())
    }

    fn go_forward(&mut self, window: &mut Window, cx: &mut App) -> Option<FocusHandle> {
        if self.history_ix + 1 >= self.history.len() {
            return None;
        }
        self.history_ix += 1;
        let target = self.history[self.history_ix].clone();
        let ix = self.ensure(&target, false, window, cx);
        self.touch_recent(&target);
        self.active = target;
        Some(self.cache[ix].focus.clone())
    }

    fn set_view_ref(&mut self, new_ref: ViewRef, cx: &mut App) {
        let old = self.active.clone();
        if new_ref != old {
            // Drop any stale cached view that already had `new_ref` so the
            // active (focused) view stays the sole entry for `new_ref`.
            if let Some(dup_ix) = self.cache.iter().position(|c| c.view_ref == new_ref) {
                let evicted = self.cache.remove(dup_ix);
                app_views::flush(&evicted.view, cx);
            }
        }
        if let Some(entry) = self.cache.iter_mut().find(|c| c.view_ref == old) {
            entry.view_ref = new_ref.clone();
            entry.reload_labels(&self.store, cx);
        }
        if let Some(slot) = self.history.get_mut(self.history_ix) {
            *slot = new_ref.clone();
        }
        self.recents.retain(|r| r != &old && r != &new_ref);
        self.recents.insert(0, new_ref.clone());
        self.recents.truncate(MAX_RECENTS);
        self.active = new_ref;
    }

    fn reload_labels(&mut self, cx: &App) {
        for entry in &mut self.cache {
            entry.reload_labels(&self.store, cx);
        }
    }

    fn flush_all(&self, cx: &mut App) {
        for entry in &self.cache {
            app_views::flush(&entry.view, cx);
        }
    }

    fn active_entry(&self) -> &CachedView {
        self.cache.iter().find(|c| c.view_ref == self.active).unwrap_or(&self.cache[0])
    }

    fn can_back(&self) -> bool {
        self.history_ix > 0
    }

    fn can_forward(&self) -> bool {
        self.history_ix + 1 < self.history.len()
    }

    fn label_of(&self, view_ref: &ViewRef, cx: &App) -> SharedString {
        if let Some(entry) = self.cache.iter().find(|c| &c.view_ref == view_ref) {
            return entry.title();
        }
        let (repo_name, item) = resolve_labels(&self.store, view_ref, cx);
        match item {
            Some(item) => format!("#{} {}", item.number, item.title).into(),
            None => view_ref.title_with(repo_name.as_deref()),
        }
    }

    fn nav_state(&self, cx: &App) -> titlebar::NavState {
        let back_label = self.history_ix.checked_sub(1).and_then(|i| self.history.get(i)).map(|v| self.label_of(v, cx));
        let forward_label = self.history.get(self.history_ix + 1).map(|v| self.label_of(v, cx));
        titlebar::NavState {
            can_back: self.can_back(),
            can_forward: self.can_forward(),
            back_label,
            forward_label,
        }
    }

    fn recent_items(&self, cx: &App) -> Vec<RecentItem> {
        let drafts = self.store.read(cx).drafts().read(cx);
        let build = |view_ref: &ViewRef| -> RecentItem {
            let (repo_name, item) = match self.cache.iter().find(|c| &c.view_ref == view_ref) {
                Some(entry) => (entry.repo_name.clone(), entry.item.clone()),
                None => resolve_labels(&self.store, view_ref, cx),
            };
            let title = match &item {
                Some(item) => format!("#{} {}", item.number, item.title).into(),
                None => view_ref.title_with(repo_name.as_deref()),
            };
            let subtitle = item.as_ref().map(|i| SharedString::from(i.repo.clone()));
            let draft_count = match *view_ref {
                ViewRef::Pr { id } => drafts.count(id),
                _ => 0,
            };
            RecentItem {
                view_ref: view_ref.clone(),
                title,
                subtitle,
                item,
                drafts: draft_count,
                current: view_ref == &self.active,
            }
        };
        let mut out: Vec<RecentItem> = self.recents.iter().map(build).collect();
        // Always include PRs with unsent inline drafts so they are never lost.
        for (pr_id, _) in drafts.prs() {
            let view_ref = ViewRef::Pr { id: pr_id };
            if !out.iter().any(|item| item.view_ref == view_ref) {
                out.push(build(&view_ref));
            }
        }
        out
    }

    fn dump(&self, cx: &App) -> SavedNav {
        let flat = app_views::flat_of(&self.active_entry().view, cx).unwrap_or(false);
        SavedNav { view: self.active.clone(), flat }
    }
}

/// The width of the nav box as last drawn (a GPUI global), so a new list view
/// knows its pane's width before its first layout.
#[derive(Clone, Copy, Default)]
pub struct NavWidth(pub f32);

impl gpui_kit::Global for NavWidth {}

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-k", OpenPalette, None),
        KeyBinding::new("ctrl-tab", OpenRecents, None),
        KeyBinding::new("ctrl-shift-tab", OpenRecentsPrev, None),
        KeyBinding::new("alt-left", GoBack, None),
        KeyBinding::new("alt-right", GoForward, None),
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-=", IncreaseFontSize, None),
        KeyBinding::new("ctrl-+", IncreaseFontSize, None),
        KeyBinding::new("ctrl--", DecreaseFontSize, None),
        KeyBinding::new("ctrl-0", ResetFontSize, None),
    ]);
}

pub struct Workspace {
    /// The account this window shows. Every read and write goes here.
    store: Entity<Store>,
    nav: SingleNav,
    footer: Entity<Footer>,
    pinned: Vec<RepoSummary>,
    inbox_unread: u32,
    /// The labelled sidebar is shown; false: the icon rail (Ctrl+B). The
    /// saved choice, for windows that are not narrow.
    sidebar_open: bool,
    /// Ctrl+B in a narrow window: the sidebar shows until the next resize.
    narrow_open: bool,
    /// The window width as last drawn, to notice a resize.
    window_width: Pixels,
    /// False in a bench run: it neither loads nor overwrites the user's layout.
    save_layout: bool,
    /// The command palette, while open, and the focus it came from.
    palette: Option<Entity<Palette>>,
    palette_return: Option<FocusHandle>,
    _palette_subscription: Option<Subscription>,
    /// The `Ctrl+Tab` recent-item switcher, while open, and the focus it came from.
    recents: Option<Entity<Recents>>,
    recents_return: Option<FocusHandle>,
    _recents_subscription: Option<Subscription>,
    /// The sign-in dialog, while open, and the focus it came from.
    sign_in: Option<Entity<SignIn>>,
    sign_in_return: Option<FocusHandle>,
    _sign_in_subscription: Option<Subscription>,
    /// The "Appearance…" dialog, while open, and the focus it came from.
    appearance: Option<Entity<Appearance>>,
    appearance_return: Option<FocusHandle>,
    _appearance_subscription: Option<Subscription>,
    /// The "Merge all green" dialog, while open, and the focus it came from.
    merge_batch: Option<Entity<MergeBatch>>,
    merge_batch_return: Option<FocusHandle>,
    _merge_batch_subscription: Option<Subscription>,
    /// `--open-menu`: menus shown at launch for screenshots.
    menu_preview: Vec<Entity<PopupMenu>>,
    /// The palette and dialogs as drawn, kept while they animate out.
    palette_exit: motion::Exiting<Palette>,
    recents_exit: motion::Exiting<Recents>,
    sign_in_exit: motion::Exiting<SignIn>,
    appearance_exit: motion::Exiting<Appearance>,
    merge_batch_exit: motion::Exiting<MergeBatch>,
    _save_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    /// The account this window shows.
    pub fn store(&self) -> &Entity<Store> {
        &self.store
    }

    pub fn new(save_layout: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::bench::mark("workspace_new", cx);
        let store = Accounts::active(cx);
        let open_home = save_layout && crate::views::settings::open_home(&store, cx);
        let sidebar_open = !save_layout
            || store.read(cx).db().read(|c| layout::setting(c, SIDEBAR_KEY)).ok().flatten().as_deref() != Some("\"closed\"");

        let saved = (!open_home && save_layout)
            .then(|| store.read(cx).db().read(|c| layout::setting(c, NAV_KEY)).ok().flatten())
            .flatten()
            .and_then(|json| serde_json::from_str::<SavedNav>(&json).ok());
        let (initial, flat) = match saved {
            _ if open_home => (ViewRef::Home, false),
            Some(nav) => (nav.view, nav.flat),
            None => (ViewRef::Inbox, false),
        };
        let nav = SingleNav::new(store.clone(), initial, flat, window, cx);

        let footer = cx.new(|cx| Footer::new(store.clone(), cx));
        let drafts = store.read(cx).drafts().clone();
        let subscriptions = vec![
            cx.subscribe_in(&footer, window, |this, _, ev: &FooterEvent, window, cx| match ev {
                FooterEvent::SignIn => this.open_sign_in(window, cx),
                FooterEvent::Switch(store) => this.switch_to(store.clone(), window, cx),
            }),
            cx.observe_global::<Accounts>(|_, cx| cx.notify()),
            // GPUI also calls this once after the window opens; act only on
            // a real change.
            cx.observe_window_appearance(window, {
                let mut seen = window.appearance();
                move |this, window, cx| {
                    if window.appearance() != seen {
                        seen = window.appearance();
                        this.on_system_appearance(window, cx);
                    }
                }
            }),
            // Sidebar and rail show unsent draft indicators.
            cx.observe(&drafts, |_, _, cx| cx.notify()),
            store::on_change(cx, &store, Scope::REPOS | Scope::ISSUES, Self::load_pinned),
            store::on_change(cx, &store, Scope::INBOX, Self::load_inbox_unread),
            store::on_change(cx, &store, Scope::REPOS | Scope::ISSUES | Scope::PR, |this, cx| {
                this.nav.reload_labels(cx);
                cx.notify();
            }),
        ];

        let mut this = Self {
            store,
            nav,
            footer,
            pinned: Vec::new(),
            inbox_unread: 0,
            sidebar_open,
            narrow_open: false,
            window_width: window.viewport_size().width,
            save_layout,
            palette: None,
            palette_return: None,
            _palette_subscription: None,
            recents: None,
            recents_return: None,
            _recents_subscription: None,
            sign_in: None,
            sign_in_return: None,
            _sign_in_subscription: None,
            appearance: None,
            appearance_return: None,
            _appearance_subscription: None,
            merge_batch: None,
            merge_batch_return: None,
            _merge_batch_subscription: None,
            menu_preview: Vec::new(),
            palette_exit: Default::default(),
            recents_exit: Default::default(),
            sign_in_exit: Default::default(),
            appearance_exit: Default::default(),
            merge_batch_exit: Default::default(),
            _save_task: None,
            _subscriptions: subscriptions,
        };
        this.load_pinned(cx);
        this.load_inbox_unread(cx);
        warn_on_quit(window, cx);
        crate::bench::mark("workspace_built", cx);
        // Keys need a focused element; start on the active view.
        cx.defer_in(window, move |this, window, cx| {
            this.focus_active(window, cx);
        });
        this
    }

    fn on_toggle_open_home(&mut self, _: &ToggleOpenHome, _: &mut Window, cx: &mut Context<Self>) {
        let on = !crate::views::settings::open_home(&self.store, cx);
        crate::views::settings::set_open_home(&self.store, on, cx);
    }

    /// Show `view_ref`: switch the active view to it.
    pub fn open(&mut self, view_ref: ViewRef, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.nav.open(view_ref, window, cx);
        window.focus(&focus, cx);
        self.schedule_save(window, cx);
        cx.notify();
    }

    /// Switch to a cached view of `view_ref`'s kind (keeping its query or
    /// repo filter), else open `view_ref`. A Search view also gets its bar
    /// focused with the query selected, so typing replaces it.
    pub fn go_to(&mut self, view_ref: ViewRef, window: &mut Window, cx: &mut Context<Self>) {
        let (focus, view) = self.nav.go_to(view_ref, window, cx);
        window.focus(&focus, cx);
        if let Ok(search) = view.downcast::<crate::views::search::SearchView>() {
            search.update(cx, |search, cx| search.select_bar(window, cx));
        }
        self.schedule_save(window, cx);
        cx.notify();
    }

    fn on_go_to(&mut self, action: &GoTo, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to(action.0.clone(), window, cx);
    }

    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.nav.go_back(window, cx) {
            window.focus(&focus, cx);
            self.schedule_save(window, cx);
            cx.notify();
        }
    }

    pub fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.nav.go_forward(window, cx) {
            window.focus(&focus, cx);
            self.schedule_save(window, cx);
            cx.notify();
        }
    }

    fn on_go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        self.go_back(window, cx);
    }

    fn on_go_forward(&mut self, _: &GoForward, window: &mut Window, cx: &mut Context<Self>) {
        self.go_forward(window, cx);
    }

    fn on_open_recents(&mut self, _: &OpenRecents, window: &mut Window, cx: &mut Context<Self>) {
        self.open_recents(false, window, cx);
    }

    fn on_open_recents_prev(&mut self, _: &OpenRecentsPrev, window: &mut Window, cx: &mut Context<Self>) {
        self.open_recents(true, window, cx);
    }

    fn open_recents(&mut self, step_back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.recents.is_some() {
            self.close_recents(window, cx);
            return;
        }
        if self.palette.is_some() {
            self.close_palette(window, cx);
        }
        if self.sign_in.is_some() || self.appearance.is_some() || self.merge_batch.is_some() {
            return;
        }
        let items = self.nav.recent_items(cx);
        if items.is_empty() {
            return;
        }
        self.recents_return = window.focused(cx);
        let recents = cx.new(|cx| Recents::new(items, step_back, window, cx));
        self._recents_subscription = Some(cx.subscribe_in(&recents, window, Self::on_recents_event));
        self.recents = Some(recents);
        cx.notify();
    }

    fn close_recents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recents = None;
        self._recents_subscription = None;
        match self.recents_return.take() {
            Some(focus) => window.focus(&focus, cx),
            None => self.focus_active(window, cx),
        }
        cx.notify();
    }

    fn on_recents_event(&mut self, _: &Entity<Recents>, event: &RecentsEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            RecentsEvent::Dismiss => self.close_recents(window, cx),
            RecentsEvent::Open(view_ref) => {
                self.recents = None;
                self._recents_subscription = None;
                self.recents_return = None;
                self.open(view_ref.clone(), window, cx);
            }
        }
    }

    fn on_open_view(&mut self, action: &OpenView, window: &mut Window, cx: &mut Context<Self>) {
        self.open(action.0.clone(), window, cx);
    }

    /// The view now shows a new `ViewRef`; record it, save, and redraw.
    fn on_set_view_ref(&mut self, action: &SetViewRef, window: &mut Window, cx: &mut Context<Self>) {
        self.nav.set_view_ref(action.0.clone(), cx);
        self.schedule_save(window, cx);
        cx.notify();
    }

    fn on_save_layout(&mut self, _: &SaveLayout, window: &mut Window, cx: &mut Context<Self>) {
        self.schedule_save(window, cx);
    }

    fn on_open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
            return;
        }
        if self.recents.is_some() {
            self.close_recents(window, cx);
        }
        self.palette_return = window.focused(cx);
        let auth = self.footer.read(cx).auth().cloned();
        let palette = cx.new(|cx| Palette::new(self.store.clone(), &self.pinned, auth.as_ref(), window, cx));
        self._palette_subscription = Some(cx.subscribe_in(&palette, window, Self::on_palette_event));
        self.palette = Some(palette);
        cx.notify();
    }

    fn on_open_sign_in(&mut self, _: &OpenSignIn, window: &mut Window, cx: &mut Context<Self>) {
        self.open_sign_in(window, cx);
    }

    /// Show the sign-in dialog to add another account (from the account menu).
    pub(crate) fn open_add_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Focus was on the closing dropdown menu; return to the active view on Cancel.
        self.open_sign_in_with(false, window, cx);
    }

    /// Show the sign-in dialog (once the footer has read the sign-in state).
    fn open_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_sign_in_with(true, window, cx);
    }

    fn open_sign_in_with(&mut self, remember_focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = self.footer.read(cx).auth().cloned() else { return };
        if self.sign_in.is_some() {
            return;
        }
        // "Add account…" waits for an open dialog. The automatic prompt does
        // not: the footer sends it only once.
        if !remember_focus && (self.appearance.is_some() || self.merge_batch.is_some()) {
            return;
        }
        if self.palette.is_some() {
            self.close_palette(window, cx);
        }
        if self.recents.is_some() {
            self.close_recents(window, cx);
        }
        self.sign_in_return = remember_focus.then(|| window.focused(cx)).flatten();
        let dialog = cx.new(|cx| SignIn::new(self.store.clone(), auth, window, cx));
        self._sign_in_subscription = Some(cx.subscribe_in(&dialog, window, |this, _, ev: &SignInEvent, window, cx| {
            this.close_sign_in(window, cx);
            if let SignInEvent::Done { switch: Some(store) } = ev {
                this.switch_to(store.clone(), window, cx);
            }
        }));
        self.sign_in = Some(dialog);
        cx.notify();
    }

    fn on_open_appearance(&mut self, _: &OpenAppearance, window: &mut Window, cx: &mut Context<Self>) {
        self.open_appearance(window, cx);
    }

    /// Windows switched between dark and light app mode. In System mode,
    /// show the other mode's colours; GPUI also resets the title bar to the
    /// OS mode, so set it back to the palette in every mode. While the
    /// Appearance dialog is open it shows the mode being edited instead.
    fn on_system_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let system = cx.try_global::<crate::theme::Choices>().is_none_or(|c| c.mode.is_none());
        if system && self.appearance.is_none() {
            crate::theme::apply(None, Some(window), cx);
        } else {
            crate::theme::sync_title_bar(window, cx.palette().dark);
        }
        window.refresh();
    }

    /// Show `menus` near the top left (`--open-menu`, see `menu_preview.rs`).
    pub(crate) fn preview_menus(&mut self, menus: Vec<Entity<PopupMenu>>, cx: &mut Context<Self>) {
        self.menu_preview = menus;
        cx.notify();
    }

    /// Stop showing the `--open-menu` preview and hand back its menus.
    pub(crate) fn take_preview_menus(&mut self, cx: &mut Context<Self>) -> Vec<Entity<PopupMenu>> {
        cx.notify();
        std::mem::take(&mut self.menu_preview)
    }

    /// Show the "Appearance…" dialog (from the rail's theme menu or Ctrl+K).
    pub(crate) fn open_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.appearance.is_some() || self.sign_in.is_some() {
            return;
        }
        if self.palette.is_some() {
            self.close_palette(window, cx);
        }
        if self.recents.is_some() {
            self.close_recents(window, cx);
        }
        self.appearance_return = window.focused(cx);
        let dialog = cx.new(|cx| Appearance::new(self.store.clone(), window, cx));
        self._appearance_subscription =
            Some(cx.subscribe_in(&dialog, window, |this, _, _: &AppearanceEvent, window, cx| {
                this.appearance = None;
                this._appearance_subscription = None;
                match this.appearance_return.take() {
                    Some(focus) => window.focus(&focus, cx),
                    None => this.focus_active(window, cx),
                }
                cx.notify();
            }));
        self.appearance = Some(dialog);
        cx.notify();
    }

    /// Step the font size (`None`: back to the default) and save it as
    /// `font_size`. While the Appearance dialog is open its choice changes
    /// instead: Done saves it, Cancel puts it back.
    pub(crate) fn step_font_size(&mut self, bigger: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.appearance.clone() {
            dialog.update(cx, |dialog, cx| dialog.step_size(bigger, window, cx));
            return;
        }
        let mut fonts = cx.try_global::<crate::fonts::Fonts>().copied().unwrap_or_default();
        let size = bigger.map_or(crate::fonts::DEFAULT_SIZE, |bigger| fonts.step_size(bigger));
        if size == fonts.size {
            return;
        }
        fonts.size = size;
        cx.set_global(fonts);
        gpui_kit::component::Theme::update(cx, |t| crate::fonts::write_kit(&fonts, t));
        window.refresh();
        let db = self.store.read(cx).db().clone();
        let value = size.to_string();
        cx.background_spawn(async move {
            let _ = db.write(|c| layout::set_setting(c, "font_size", &value));
        })
        .detach();
    }

    /// The open "Appearance…" dialog, if any.
    pub(crate) fn appearance(&self) -> Option<&Entity<Appearance>> {
        self.appearance.as_ref()
    }

    fn on_open_merge_batch(&mut self, action: &OpenMergeBatch, window: &mut Window, cx: &mut Context<Self>) {
        self.open_merge_batch(action.0.clone(), window, cx);
    }

    /// Show the "Merge all green" dialog for `ids`.
    pub(crate) fn open_merge_batch(&mut self, ids: Vec<fl_types::IssueId>, window: &mut Window, cx: &mut Context<Self>) {
        if self.merge_batch.is_some() || self.sign_in.is_some() || self.appearance.is_some() {
            return;
        }
        if self.palette.is_some() {
            self.close_palette(window, cx);
        }
        if self.recents.is_some() {
            self.close_recents(window, cx);
        }
        self.merge_batch_return = window.focused(cx);
        let dialog = cx.new(|cx| MergeBatch::new(self.store.clone(), ids, window, cx));
        self._merge_batch_subscription =
            Some(cx.subscribe_in(&dialog, window, |this, _, _: &MergeBatchEvent, window, cx| {
                this.merge_batch = None;
                this._merge_batch_subscription = None;
                match this.merge_batch_return.take() {
                    Some(focus) => window.focus(&focus, cx),
                    None => this.focus_active(window, cx),
                }
                cx.notify();
            }));
        self.merge_batch = Some(dialog);
        cx.notify();
    }

    /// The open "Merge all green" dialog, if any.
    #[cfg(test)]
    pub(crate) fn merge_batch(&self) -> Option<&Entity<MergeBatch>> {
        self.merge_batch.as_ref()
    }

    fn close_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.sign_in.take() {
            dialog.update(cx, |dialog, _| dialog.cancel());
        }
        self._sign_in_subscription = None;
        match self.sign_in_return.take() {
            Some(focus) => window.focus(&focus, cx),
            None => self.focus_active(window, cx),
        }
        cx.notify();
    }

    /// Hide the palette and give focus back to where it came from.
    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self._palette_subscription = None;
        match self.palette_return.take() {
            Some(focus) => window.focus(&focus, cx),
            None => self.focus_active(window, cx),
        }
        cx.notify();
    }

    fn on_palette_event(&mut self, _: &Entity<Palette>, event: &PaletteEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.close_palette(window, cx);
        let PaletteEvent::Run(run) = event else { return };
        match run {
            // Dispatch is deferred, so it runs with focus back on the view.
            Run::Action(action) => window.dispatch_action(action.boxed_clone(), cx),
            Run::OpenSaved(view) => {
                let view_ref = match view.kind {
                    QueueKind::Inbox => ViewRef::Inbox,
                    QueueKind::Pulls => ViewRef::Pulls { repo_id: None },
                    QueueKind::Issues => ViewRef::Issues { repo_id: None },
                    QueueKind::Reviews => ViewRef::Reviews,
                    QueueKind::Home => ViewRef::Home,
                };
                self.open(view_ref, window, cx);
                let content = self.nav.active_entry().view.clone();
                crate::views::set_filter(&content, &view.query, window, cx);
            }
            Run::DeleteView(id) => {
                let (id, store) = (*id, self.store.clone());
                let db = store.read(cx).db().clone();
                let task = cx.background_spawn(async move { db.write(|c| views::delete(c, id)) });
                cx.spawn(async move |_, cx| {
                    if task.await.is_ok() {
                        cx.update(|cx| Store::emit_changed(&store, Scope::VIEWS, cx));
                    }
                })
                .detach();
            }
            Run::SwitchAccount(id) => self.switch_to_account(*id, window, cx),
        }
    }

    fn on_toggle_theme(&mut self, _: &ToggleTheme, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_theme(window, cx);
    }

    pub(crate) fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = if cx.theme().is_dark() { ThemeMode::Light } else { ThemeMode::Dark };
        self.set_mode(Some(mode), window, cx);
    }

    /// Show `mode` (`None`: follow the system) and save it as `theme`.
    pub(crate) fn set_mode(&mut self, mode: Option<ThemeMode>, window: &mut Window, cx: &mut Context<Self>) {
        let mut choices = cx.try_global::<crate::theme::Choices>().copied().unwrap_or_default();
        choices.mode = mode;
        cx.set_global(choices);
        crate::theme::apply(mode, Some(window), cx);
        window.refresh();
        let value = choices.settings().into_iter().find(|(key, _)| *key == "theme").and_then(|(_, v)| v);
        let db = self.store.read(cx).db().clone();
        cx.background_spawn(async move {
            let _ = db.write(|c| match &value {
                Some(v) => layout::set_setting(c, "theme", v),
                None => layout::delete_setting(c, "theme"),
            });
        })
        .detach();
    }

    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_sidebar(window, cx);
    }

    /// The labelled sidebar is on show, not the icon rail.
    fn shows_sidebar(&self) -> bool {
        if self.window_width < px(NARROW) { self.narrow_open } else { self.sidebar_open }
    }

    /// Swap the labelled sidebar and the icon rail, and save the choice. In a
    /// narrow window the swap lasts until the next resize and is not saved.
    pub(crate) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let narrow = self.window_width < px(NARROW);
        if narrow {
            self.narrow_open = !self.narrow_open;
        } else {
            self.sidebar_open = !self.sidebar_open;
        }
        cx.notify();
        // A click on the sidebar's own button leaves focus nowhere; keys need it.
        self.focus_active(window, cx);
        if narrow || !self.save_layout {
            return;
        }
        let open = self.sidebar_open;
        let db = self.store.read(cx).db().clone();
        cx.background_spawn(async move {
            let _ = db.write(|c| {
                if open { layout::delete_setting(c, SIDEBAR_KEY) } else { layout::set_setting(c, SIDEBAR_KEY, "\"closed\"") }
            });
        })
        .detach();
    }

    #[cfg(test)]
    pub(crate) fn sidebar_open(&self) -> bool {
        self.sidebar_open
    }

    pub(crate) fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.footer.update(cx, |footer, cx| footer.sign_out(cx));
    }

    fn on_sign_out(&mut self, _: &SignOut, _: &mut Window, cx: &mut Context<Self>) {
        self.sign_out(cx);
    }

    /// Remove the account on screen (D6): ask first, naming what is not
    /// sent yet, then switch to another account and delete this one's
    /// token, database and clones. The only account cannot be removed.
    pub(crate) fn remove_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let login = Accounts::login_of(&self.store, cx).unwrap_or_else(|| "this account".to_owned());
        let unsent = store.db().read(fl_sync::queue::unsent).unwrap_or(0);
        let (prs, drafts) = store.drafts().read(cx).totals();
        let mut detail = format!("Forkline deletes {login}'s cached data, clones and sign-in from this computer.");
        if unsent > 0 {
            let actions = if unsent == 1 { "1 action".to_owned() } else { format!("{unsent} actions") };
            detail.push_str(&format!(" {actions} not sent to GitHub yet will be lost."));
        }
        if drafts > 0 {
            detail.push_str(&format!(" {}, lost too.", drafts::warning(prs, drafts)));
        }
        let title = format!("Remove {login}?");
        let answer = window.prompt(PromptLevel::Warning, &title, Some(&detail), &["Remove", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update_in(cx, |this, window, cx| this.remove_now(window, cx));
            }
        })
        .detach();
    }

    fn remove_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.store.clone();
        let next = match Accounts::other(&old, cx) {
            Ok(Some(next)) => next,
            Ok(None) => return Store::notice(&old, "Add another account first, or sign out instead.", cx),
            Err(e) => return Store::notice(&old, format!("Cannot remove the account: {e:#}"), cx),
        };
        // No flush or layout save: the account and its database go away.
        let save_layout = self.save_layout;
        // Not inside this workspace's update: the new one replaces it. The
        // old account leaves the list before the new workspace is built, so
        // its footer does not watch it.
        window.defer(cx, move |window, cx| {
            if let Err(e) = Accounts::activate(next, cx) {
                Store::notice(&old, format!("Cannot remove the account: {e:#}"), cx);
                return;
            }
            let task = Accounts::remove(old, cx);
            show_active(save_layout, window, cx);
            cx.spawn(async move |cx| {
                if let Err(e) = task.await {
                    // `remove` words the whole message.
                    cx.update(|cx| Store::notice(&Accounts::active(cx), format!("{e:#}"), cx));
                }
            })
            .detach();
        });
    }

    /// The sign-in state, once the footer has read it.
    pub(crate) fn auth<'a>(&self, cx: &'a App) -> Option<&'a fl_types::AuthState> {
        self.footer.read(cx).auth()
    }

    /// Focus the active view.
    fn focus_active(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.nav.active_entry().focus, cx);
    }

    /// The active content view.
    #[cfg(test)]
    pub(crate) fn active_view(&self, _window: &Window, _cx: &App) -> Option<gpui_kit::AnyView> {
        Some(self.nav.active_entry().view.clone())
    }

    #[cfg(test)]
    pub(crate) fn footer(&self) -> &Entity<Footer> {
        &self.footer
    }

    #[cfg(test)]
    pub(crate) fn inbox_unread(&self) -> u32 {
        self.inbox_unread
    }

    /// The open sign-in dialog, if any.
    #[cfg(test)]
    pub(crate) fn sign_in(&self) -> Option<&Entity<SignIn>> {
        self.sign_in.as_ref()
    }

    /// The open command palette, if any.
    #[cfg(test)]
    pub(crate) fn palette(&self) -> Option<&Entity<Palette>> {
        self.palette.as_ref()
    }

    /// The open `Ctrl+Tab` recent-item switcher, if any.
    #[cfg(test)]
    pub(crate) fn recents(&self) -> Option<&Entity<Recents>> {
        self.recents.as_ref()
    }

    /// Cached views in visit order (active one marked `*`).
    #[cfg(test)]
    pub(crate) fn tab_groups(&self, _cx: &App) -> Vec<Vec<String>> {
        vec![
            self.nav
                .cache
                .iter()
                .map(|c| {
                    let title = c.title().to_string();
                    if c.view_ref == self.nav.active { format!("*{title}") } else { title }
                })
                .collect(),
        ]
    }

    fn load_pinned(&mut self, cx: &mut Context<Self>) {
        let task = self.store.read(cx).read(cx, repo::pinned);
        cx.spawn(async move |this, cx| {
            if let Ok(pinned) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.pinned = pinned;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn load_inbox_unread(&mut self, cx: &mut Context<Self>) {
        let task = self.store.read(cx).read(cx, inbox::unread_count);
        cx.spawn(async move |this, cx| {
            if let Ok(count) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.inbox_unread = count;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Open `account_id` if needed and switch this window to it.
    pub(crate) fn switch_to_account(&mut self, account_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        match Accounts::open_account(account_id, cx) {
            Ok(store) => self.switch_to(store, window, cx),
            Err(e) => Store::notice(&self.store, format!("Cannot switch accounts: {e:#}"), cx),
        }
    }

    /// Show another open account in this window: send what waits for its
    /// Undo, save the active view, then build a new workspace for `store`.
    pub(crate) fn switch_to(&mut self, store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) {
        if store == self.store {
            return;
        }
        self.nav.flush_all(cx);
        self.save_layout_now(cx);
        let (old, save_layout) = (self.store.clone(), self.save_layout);
        // Not inside this workspace's update: the new one replaces it.
        window.defer(cx, move |window, cx| {
            if let Err(e) = Accounts::activate(store, cx) {
                Store::notice(&old, format!("Cannot switch accounts: {e:#}"), cx);
                return;
            }
            show_active(save_layout, window, cx);
        });
    }

    fn save_layout_now(&mut self, cx: &mut Context<Self>) {
        if !self.save_layout {
            return;
        }
        self._save_task = None;
        if let Ok(json) = serde_json::to_string(&self.nav.dump(cx)) {
            let _ = self.store.read(cx).db().write(|c| layout::set_setting(c, NAV_KEY, &json));
        }
    }

    /// Save the active view a moment after the last change.
    fn schedule_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.save_layout {
            return;
        }
        let db = self.store.read(cx).db().clone();
        self._save_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let json = cx.update(|_, cx| {
                this.read_with(cx, |this, cx| serde_json::to_string(&this.nav.dump(cx)).ok()).ok().flatten()
            });
            let Ok(Some(json)) = json else { return };
            cx.background_executor()
                .spawn(async move {
                    let _ = db.write(|c| layout::set_setting(c, NAV_KEY, &json));
                })
                .await;
        }));
    }
}

/// Replace the window's root with a new workspace for the active account.
fn show_active(save_layout: bool, window: &mut Window, cx: &mut App) {
    window.replace_root(cx, |window, cx| {
        let ws = cx.new(|cx| Workspace::new(save_layout, window, cx));
        gpui_kit::component::Root::new(ws, window, cx)
    });
}

/// Closing the window with unsent inline drafts asks first: they live in
/// memory only. "Quit" closes the window (the app quits with its last one).
fn warn_on_quit(window: &mut Window, cx: &App) {
    let prompting = Rc::new(Cell::new(false));
    let confirmed = Rc::new(Cell::new(false));
    window.on_window_should_close(cx, move |window, cx| {
        let (prs, n) = Accounts::draft_totals(cx);
        if n == 0 || confirmed.get() {
            return true;
        }
        if !prompting.get() {
            prompting.set(true);
            let detail = format!("{}. Quitting drops them.", drafts::warning(prs, n));
            let answer =
                window.prompt(PromptLevel::Warning, "Quit Forkline?", Some(&detail), &["Quit", "Cancel"], cx);
            let (prompting, confirmed) = (prompting.clone(), confirmed.clone());
            window
                .spawn(cx, async move |cx| {
                    prompting.set(false);
                    if answer.await == Ok(0) {
                        confirmed.set(true);
                        let _ = cx.update(|window, _| window.remove_window());
                    }
                })
                .detach();
        }
        false
    });
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.nav.active.clone();
        let titlebar_nav = self.nav.nav_state(cx);
        cx.set_global(NavContext { back_label: titlebar_nav.back_label.clone() });
        let draft_prs = self.store.read(cx).drafts().read(cx).prs();
        let auth = self.footer.read(cx).auth();
        let signed_in = auth.is_none_or(|a| a.signed_in);
        let login = match auth {
            Some(a) if a.signed_in => Some(a.login.clone().unwrap_or_else(|| "?".to_owned())),
            Some(_) => Accounts::login_of(&self.store, cx),
            None if !self.store.read(cx).read_only() => Accounts::login_of(&self.store, cx),
            None => None,
        };
        let (ws, pinned, login) = (cx.entity(), &self.pinned, login.as_deref());
        if self.window_width != window.viewport_size().width {
            self.window_width = window.viewport_size().width;
            self.narrow_open = false;
        }
        let nav = if self.shows_sidebar() {
            sidebar::render(&ws, Some(&active), self.inbox_unread, pinned, &draft_prs, login, cx).into_any_element()
        } else {
            rail::render(&ws, Some(&active), self.inbox_unread, pinned, &draft_prs, login.map(|l| (l, signed_in)), cx).into_any_element()
        };
        // The new nav shows at once in a box whose width eases to its own:
        // the sidebar is clipped while the box grows, the rail sits at the
        // left of a shrinking box.
        let nav_width = if self.shows_sidebar() { crate::theme::scaled(SIDEBAR_WIDTH).to_pixels(window.rem_size()) } else { px(RAIL_WIDTH) };
        let nav_width = crate::motion::ease_to("nav-width", f32::from(nav_width), crate::motion::SIDEBAR, window, cx);
        cx.set_global(NavWidth(nav_width));
        let nav = div()
            .id("nav")
            .test_support()
            .w(px(nav_width))
            .h_full()
            .flex_none()
            .overflow_hidden()
            .bg(cx.palette().surface)
            .child(nav);
        let main_pane = {
            let view = self.nav.active_entry().view.clone();
            let id = ElementId::NamedInteger("view-enter".into(), view.entity_id().as_u64());
            let content = div()
                .size_full()
                .border_l_1()
                .border_color(cx.palette().border)
                .child(view);
            crate::motion::fade_in(id, content, crate::motion::TAB)
        };
        // Overlays draw while they enter and, after closing, while they
        // exit (as an inert copy).
        let palette = self.palette_exit.sample("palette", self.palette.as_ref(), motion::MENU, window, cx);
        let recents = self.recents_exit.sample("recents", self.recents.as_ref(), motion::MENU, window, cx);
        let sign_in = self.sign_in_exit.sample("sign-in", self.sign_in.as_ref(), motion::DIALOG, window, cx);
        let appearance = self.appearance_exit.sample("appearance", self.appearance.as_ref(), motion::DIALOG, window, cx);
        let merge_batch = self.merge_batch_exit.sample("merge-batch", self.merge_batch.as_ref(), motion::DIALOG, window, cx);
        v_flex()
            .id("workspace")
            .key_context("Workspace")
            .on_action(cx.listener(Self::on_toggle_theme))
            .on_action(cx.listener(Self::on_open_view))
            .on_action(cx.listener(Self::on_go_to))
            .on_action(cx.listener(Self::on_go_back))
            .on_action(cx.listener(Self::on_go_forward))
            .on_action(cx.listener(Self::on_open_recents))
            .on_action(cx.listener(Self::on_open_recents_prev))
            .on_action(cx.listener(Self::on_set_view_ref))
            .on_action(cx.listener(Self::on_save_layout))
            .on_action(cx.listener(Self::on_open_palette))
            .on_action(cx.listener(Self::on_open_sign_in))
            .on_action(cx.listener(Self::on_sign_out))
            .on_action(cx.listener(|this, _: &RemoveAccount, window, cx| this.remove_account(window, cx)))
            .on_action(cx.listener(Self::on_toggle_open_home))
            .on_action(cx.listener(Self::on_open_appearance))
            .on_action(cx.listener(Self::on_open_merge_batch))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(|this, _: &IncreaseFontSize, w, cx| this.step_font_size(Some(true), w, cx)))
            .on_action(cx.listener(|this, _: &DecreaseFontSize, w, cx| this.step_font_size(Some(false), w, cx)))
            .on_action(cx.listener(|this, _: &ResetFontSize, w, cx| this.step_font_size(None, w, cx)))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.go_back(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.go_forward(window, cx)),
            )
            .size_full()
            .bg(cx.palette().bg)
            .text_color(cx.palette().text)
            .text_body()
            .child(crate::titlebar::render(titlebar_nav, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(nav)
                    .child(div().flex_1().min_w_0().h_full().child(main_pane)),
            )
            .child(self.footer.clone())
            .children(palette.map(|(palette, t, live)| {
                // Over the main pane; a click outside the box closes it.
                deferred(
                    div()
                        .id("palette-backdrop")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .when(live, |d| {
                            d.occlude()
                                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_palette(window, cx)))
                        })
                        .child(
                            div().w_full().flex().justify_center().pt(px(80.)).child(motion::surface(
                                div()
                                    .id("palette-box")
                                    .relative()
                                    .occlude()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .child(palette)
                                    .when(!live, |d| d.child(motion::shield())),
                                t,
                                6.,
                            )),
                        ),
                )
                .with_priority(1)
            }))
            .children(recents.map(|(recents, t, live)| {
                deferred(
                    div()
                        .id("recents-backdrop")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .when(live, |d| {
                            d.occlude()
                                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_recents(window, cx)))
                        })
                        .child(
                            div().w_full().flex().justify_center().pt(px(80.)).child(motion::surface(
                                div()
                                    .id("recents-box")
                                    .relative()
                                    .occlude()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .child(recents)
                                    .when(!live, |d| d.child(motion::shield())),
                                t,
                                6.,
                            )),
                        ),
                )
                .with_priority(1)
            }))
            .children(sign_in.map(|(dialog, t, live)| {
                // Modal: the backdrop takes clicks but does not close it.
                let backdrop = cx.palette().backdrop;
                deferred(
                    div()
                        .id("signin-backdrop")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .when(live, |d| d.occlude())
                        .bg(backdrop.opacity(backdrop.a * t))
                        .flex()
                        .justify_center()
                        .pt(px(120.))
                        .child(motion::surface(
                            div().relative().child(dialog).when(!live, |d| d.child(motion::shield())),
                            t,
                            12.,
                        )),
                )
                .with_priority(2)
            }))
            .children(merge_batch.map(|(dialog, t, live)| {
                // Modal like sign-in: the backdrop takes clicks but does not close it.
                let backdrop = cx.palette().backdrop;
                deferred(
                    div()
                        .id("merge-batch-backdrop")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .when(live, |d| d.occlude())
                        .bg(backdrop.opacity(backdrop.a * t))
                        .flex()
                        .justify_center()
                        .pt(px(96.))
                        .child(motion::surface(
                            div().relative().child(dialog).when(!live, |d| d.child(motion::shield())),
                            t,
                            12.,
                        )),
                )
                .with_priority(2)
            }))
            .children(appearance.map(|(dialog, t, live)| {
                // Modal, but without a dimmed backdrop: the app behind it
                // shows each change live.
                deferred(
                    div()
                        .id("appearance-backdrop")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .when(live, |d| d.occlude())
                        .flex()
                        .justify_center()
                        .pt(px(48.))
                        .pb(px(24.))
                        .items_start()
                        // A column with a height limit: the dialog shrinks and
                        // its body scrolls in a low window.
                        .child(motion::surface(
                            div()
                                .relative()
                                .flex()
                                .flex_col()
                                .max_h_full()
                                .child(dialog)
                                .when(!live, |d| d.child(motion::shield())),
                            t,
                            12.,
                        )),
                )
                .with_priority(2)
            }))
            .children(motion::closing_menu(cx))
            .children((!self.menu_preview.is_empty()).then(|| {
                deferred(
                    h_flex()
                        .absolute()
                        .top(px(48.))
                        .left(px(64.))
                        .gap(px(12.))
                        .items_start()
                        // The same enter motion as a menu opened by its button.
                        .children(self.menu_preview.iter().map(|menu| {
                            let id = gpui_kit::ElementId::NamedInteger("menu-enter".into(), menu.entity_id().as_u64());
                            crate::motion::enter(id, div().child(menu.clone()), crate::motion::MENU, 6.)
                        })),
                )
                .with_priority(3)
            }))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{TestAppContext, WindowOptions};

    use super::*;

    use crate::test_support::{open, open_seeded};

    fn groups(ws: &Workspace, cx: &App) -> Vec<Vec<String>> {
        ws.tab_groups(cx)
    }

    /// The test window's OS appearance is always light.
    #[gpui_kit::test]
    fn an_os_mode_change_shows_the_os_mode_only_in_system_mode(cx: &mut TestAppContext) {
        use crate::theme::Choices;
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open(cx, dir.path());
        cx.run_until_parked();
        let os_changed = |cx: &mut TestAppContext, mode: Option<ThemeMode>| {
            cx.update_window(handle, |_, window, cx| {
                cx.set_global(Choices { mode, ..Choices::default() });
                crate::theme::apply(Some(ThemeMode::Dark), Some(window), cx);
                ws.update(cx, |ws, cx| ws.on_system_appearance(window, cx));
            })
            .unwrap();
            cx.read(|cx| cx.palette().name)
        };
        assert_eq!(os_changed(cx, Some(ThemeMode::Dark)), "midnight");
        assert_eq!(os_changed(cx, None), "daylight");
        // With the Appearance dialog open, the edited mode stays.
        cx.update_window(handle, |_, window, cx| ws.update(cx, |ws, cx| ws.open_appearance(window, cx))).unwrap();
        cx.run_until_parked();
        assert_eq!(os_changed(cx, None), "midnight");
    }

    /// In System mode, Esc in the Appearance dialog shows the OS mode of now,
    /// not the one from when the dialog opened.
    #[gpui_kit::test]
    fn appearance_cancel_in_system_mode_shows_the_current_os_mode(cx: &mut TestAppContext) {
        use crate::theme::Choices;
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open(cx, dir.path());
        cx.run_until_parked();
        // The OS is dark when the dialog opens...
        cx.update_window(handle, |_, window, cx| {
            cx.set_global(Choices { mode: None, ..Choices::default() });
            crate::theme::apply(Some(ThemeMode::Dark), Some(window), cx);
            ws.update(cx, |ws, cx| ws.open_appearance(window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        // ...and light (the test window's mode) when Esc is pressed.
        cx.update_window(handle, |_, window, cx| {
            ws.update(cx, |ws, cx| ws.on_system_appearance(window, cx));
            window.render_frame(cx);
            window.press("escape", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(ws.read(cx).appearance().is_none(), "Esc closes the dialog");
            assert_eq!(cx.palette().name, "daylight");
        });
    }

    #[gpui_kit::test]
    fn open_selects_an_existing_view(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open(cx, dir.path());
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            ws.update(cx, |ws, cx| {
                ws.open(ViewRef::Home, window, cx);
                ws.open(ViewRef::Inbox, window, cx);
                ws.open(ViewRef::Home, window, cx);
            });
        })
        .unwrap();
        cx.read(|cx| assert_eq!(groups(ws.read(cx), cx), [["Inbox", "*Home"]]));
    }

    #[gpui_kit::test]
    fn rail_opens_views(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open(cx, dir.path());
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("nav-pulls", cx);
        })
        .unwrap();
        cx.read(|cx| assert_eq!(groups(ws.read(cx), cx), [["Inbox", "*Pull requests"]]));

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("nav-inbox", cx);
        })
        .unwrap();
        cx.read(|cx| assert_eq!(groups(ws.read(cx), cx), [["*Inbox", "Pull requests"]]));
    }

    /// The sidebar shows first; Ctrl+B swaps it for the rail, whose buttons
    /// open the same views; the rail's expand button brings it back.
    #[gpui_kit::test]
    fn ctrl_b_collapses_the_sidebar_to_the_rail(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open(cx, dir.path());
        cx.run_until_parked();
        cx.read(|cx| assert!(ws.read(cx).sidebar_open()));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("ctrl-b", cx);
            window.render_frame(cx);
            window.click("nav-pulls", cx);
        })
        .unwrap();
        cx.read(|cx| {
            assert!(!ws.read(cx).sidebar_open());
            assert_eq!(groups(ws.read(cx), cx), [["Inbox", "*Pull requests"]]);
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("nav-expand", cx);
        })
        .unwrap();
        cx.read(|cx| assert!(ws.read(cx).sidebar_open()));
    }

    /// Below `NARROW` the rail shows, but the saved choice stays: the sidebar
    /// is back when the window is wide. Ctrl+B opens it until the next resize.
    #[gpui_kit::test]
    fn a_narrow_window_shows_the_rail_and_keeps_the_choice(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open(cx, dir.path());
        cx.run_until_parked();
        let resize = |cx: &mut TestAppContext, width: f32| {
            cx.simulate_window_resize(handle, gpui_kit::size(px(width), px(600.)));
            cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
            cx.run_until_parked();
        };
        let shows = |cx: &mut TestAppContext| cx.read(|cx| ws.read(cx).shows_sidebar());
        let nav = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.find("nav").bounds().size.width
            })
            .unwrap()
        };
        assert!(shows(cx));
        resize(cx, 999.);
        assert_eq!(nav(cx), px(RAIL_WIDTH));
        cx.update_window(handle, |_, window, cx| window.press("ctrl-b", cx)).unwrap();
        assert_eq!(nav(cx), px(SIDEBAR_WIDTH));
        resize(cx, 900.);
        assert_eq!(nav(cx), px(RAIL_WIDTH), "the next resize ends it");
        cx.run_until_parked();
        let saved = cx.read(|cx| Accounts::active(cx).read(cx).db().read(|c| layout::setting(c, SIDEBAR_KEY)).unwrap());
        assert_eq!(saved, None, "Ctrl+B in a narrow window saves nothing");
        resize(cx, 1000.);
        assert_eq!(nav(cx), px(SIDEBAR_WIDTH));
    }

    /// A collapsed sidebar is saved and opens collapsed next time.
    #[gpui_kit::test]
    fn the_collapsed_sidebar_is_remembered(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _) = open(cx, dir.path());
        cx.run_until_parked();
        let open_saved = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let (_, ws) =
                    gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| cx.new(|cx| Workspace::new(true, window, cx)))
                        .unwrap();
                ws
            })
        };
        let ws = open_saved(cx);
        cx.read(|cx| assert!(ws.read(cx).sidebar_open(), "open by default"));
        cx.update_window(handle, |_, window, cx| ws.update(cx, |ws, cx| ws.toggle_sidebar(window, cx))).unwrap();
        cx.run_until_parked();
        let ws = open_saved(cx);
        cx.read(|cx| assert!(!ws.read(cx).sidebar_open()));
    }

    #[gpui_kit::test]
    fn open_view_action_opens_a_tab(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open(cx, dir.path());
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.dispatch_action(Box::new(OpenView(ViewRef::Pr { id: 7 })), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(groups(ws.read(cx), cx), [["Inbox", "*Pull request 7"]]));
    }

    #[gpui_kit::test]
    fn keys_reach_the_content_view(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open(cx, dir.path());
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let focus = ws.read(cx).nav.active_entry().focus.clone();
            assert!(focus.is_focused(window));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn go_to_keeps_a_filtered_view(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open_seeded(
            cx,
            dir.path(),
            "INSERT INTO repos(id, node_id, owner, name, updated_at) VALUES (1,'R','o','a',0);",
        );
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            ws.update(cx, |ws, cx| {
                ws.open(ViewRef::Pulls { repo_id: Some(1) }, window, cx);
                ws.open(ViewRef::Inbox, window, cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        // Clicking Pulls returns to the cached repo-filtered Pulls view.
        cx.update_window(handle, |_, window, cx| {
            window.click("nav-pulls", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.read(|cx| assert_eq!(groups(ws.read(cx), cx), [["Inbox", "*o/a: Pull requests"]]));

        // No Issues view cached: opens the unfiltered one.
        cx.update_window(handle, |_, window, cx| {
            window.click("nav-issues", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.read(|cx| assert_eq!(groups(ws.read(cx), cx), [["Inbox", "o/a: Pull requests", "*Issues"]]));
    }

    #[gpui_kit::test]
    fn back_forward_and_saved_nav_flat_restore(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open(cx, dir.path());
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("nav-pulls", cx);
            window.render_frame(cx);
            window.click("nav-home", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(groups(ws.read(cx), cx), [["Inbox", "Pull requests", "*Home"]]));

        // Alt+Left steps back; Alt+Right steps forward; titlebar buttons match.
        cx.update_window(handle, |_, window, cx| {
            window.press("alt-left", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.read(|cx| assert_eq!(groups(ws.read(cx), cx), [["Inbox", "*Pull requests", "Home"]]));

        cx.update_window(handle, |_, window, cx| {
            window.click("titlebar-back", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.read(|cx| assert_eq!(groups(ws.read(cx), cx), [["*Inbox", "Pull requests", "Home"]]));

        cx.update_window(handle, |_, window, cx| {
            window.press("alt-right", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.read(|cx| assert_eq!(groups(ws.read(cx), cx), [["Inbox", "*Pull requests", "Home"]]));

        // Switching Pulls to flat and saving `gpui_nav` restores Pulls flat on relaunch.
        cx.update_window(handle, |_, window, cx| {
            window.press("g", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        let json = cx
            .update_window(handle, |_, window, cx| {
                let view = ws.read(cx).active_view(window, cx).unwrap();
                assert_eq!(crate::views::flat_of(&view, cx), Some(true));
                serde_json::to_string(&ws.read(cx).nav.dump(cx)).unwrap()
            })
            .unwrap();
        cx.update(|cx| {
            let db = Accounts::active(cx).read(cx).db().clone();
            db.write(|c| layout::set_setting(c, NAV_KEY, &json)).unwrap();
            let (handle2, ws2) =
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| cx.new(|cx| Workspace::new(true, window, cx)))
                    .unwrap();
            assert_eq!(groups(ws2.read(cx), cx), [["*Pull requests"]]);
            handle2
                .update(cx, |_, window, cx| {
                    let view = ws2.read(cx).active_view(window, cx).unwrap();
                    assert_eq!(crate::views::flat_of(&view, cx), Some(true));
                })
                .unwrap();
        });
    }

    #[gpui_kit::test]
    fn ctrl_tab_recents_switches_views_and_shows_unsent_drafts(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = crate::test_support::open_seeded(
            cx,
            dir.path(),
            "INSERT INTO users(id, login) VALUES (1, 'me');
             INSERT INTO repos(id, node_id, owner, name, updated_at) VALUES (1, 'R', 'o', 'a', 0);
             INSERT INTO issues(id, node_id, repo_id, number, is_pr, state, title, author_id, created_at, updated_at)
               VALUES (7, 'I', 1, 42, 1, 'open', 'ship stream', 1, 0, 10);",
        );
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            ws.update(cx, |ws, cx| {
                ws.open(ViewRef::Home, window, cx);
                ws.open(ViewRef::Pr { id: 7 }, window, cx);
                ws.open(ViewRef::Inbox, window, cx);
            });
            let drafts = ws.read(cx).store().read(cx).drafts().clone();
            drafts.update(cx, |drafts, cx| {
                drafts.push(
                    7,
                    fl_types::DraftReviewComment {
                        path: "src/lib.rs".into(),
                        side: fl_types::DiffSide::Right,
                        line: 10,
                        start_line: None,
                        body_md: "nit".into(),
                    },
                    cx,
                );
            });
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();

        // Sidebar shows the unsent-drafts row.
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find_all("nav-drafts").len(), 1);
            window.press("ctrl-tab", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();

        // Recents opens pre-selecting the previous item (PR #42), which carries its draft badge.
        cx.read(|cx| {
            let recents = ws.read(cx).recents().expect("recents open").read(cx);
            assert_eq!(recents.selected_ref(), Some(&ViewRef::Pr { id: 7 }));
            assert_eq!(recents.items()[1].drafts, 1);
        });

        // Stepping with Ctrl+Tab selects Home; Esc dismisses without switching.
        cx.update_window(handle, |_, window, cx| {
            window.press("ctrl-tab", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.read(|cx| {
            let recents = ws.read(cx).recents().expect("recents open").read(cx);
            assert_eq!(recents.selected_ref(), Some(&ViewRef::Home));
        });
        cx.update_window(handle, |_, window, cx| {
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.read(|cx| {
            assert!(ws.read(cx).recents().is_none());
            assert_eq!(groups(ws.read(cx), cx), [["*Inbox", "Home", "#42 ship stream"]]);
        });

        // Ctrl+Tab then Enter bounces right back to PR #42.
        cx.update_window(handle, |_, window, cx| {
            window.press("ctrl-tab", cx);
            window.render_frame(cx);
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(ws.read(cx).recents().is_none());
            assert_eq!(groups(ws.read(cx), cx), [["Inbox", "Home", "*#42 ship stream"]]);
        });
    }

    #[gpui_kit::test]
    fn set_view_ref_deduplicates_cached_views(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open(cx, dir.path());
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            ws.update(cx, |ws, cx| {
                ws.open(ViewRef::Search { q: "foo".into() }, window, cx);
                ws.open(ViewRef::Search { q: "bar".into() }, window, cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        let bar_id = cx.update_window(handle, |_, window, cx| ws.read(cx).active_view(window, cx).unwrap().entity_id()).unwrap();
        // Renaming the active "bar" search view to "foo" removes the older "foo"
        // entry so the focused view stays the sole rendered entry.
        cx.update_window(handle, |_, window, cx| {
            window.dispatch_action(Box::new(SetViewRef(ViewRef::Search { q: "foo".into() })), cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(groups(ws.read(cx), cx), [["Inbox", "*Search: foo"]]));
        let shown_id = cx.update_window(handle, |_, window, cx| ws.read(cx).active_view(window, cx).unwrap().entity_id()).unwrap();
        assert_eq!(shown_id, bar_id);
    }
}
