//! The main window: title bar, sidebar or rail, active view.

use std::time::{Duration, Instant};

use fl_db::queries::{inbox, layout, repo, views};
use fl_types::{QueueKind, RepoSummary, Scope};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{ActiveTheme as _, ThemeMode, h_flex, v_flex};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Context, Div, ElementId, Entity, FocusHandle, Global, InteractiveElement as _,
    IntoElement, KeyBinding, MouseButton, NavigationDirection, ParentElement as _, Pixels, PromptLevel, Render, SharedString,
    Stateful, Styled as _, Subscription, Task, TestSupportExt as _, Window, actions, deferred, div, px,
};

use crate::account_block::{ACCOUNT_ROW, AccountBlock};
use crate::appearance::{Appearance, AppearanceEvent};
use crate::merge_batch::{MergeBatch, MergeBatchEvent};
use crate::nav::{SavedNav, SingleNav};
use crate::palette::{Palette, PaletteEvent, Run};
use crate::parts::{Overlay, sheet};
use crate::recents::{Recents, RecentsEvent};
use crate::sidebar::Nav;
use crate::{motion, rail, sidebar, theme};
use crate::signin::{SignIn, SignInEvent};
use crate::accounts::Accounts;
use crate::store::{self, Store};
use crate::sync_watch::{SyncEvent, SyncWatch};
use crate::theme::{ActivePalette as _, RAIL_WIDTH, SIDEBAR_WIDTH, scaled};
use crate::tray::{Activity, ActivityClosed};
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
        SyncNow,
        ToggleActivity,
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
/// A user who comes back to the window after this long looks at it anew.
pub(crate) const AWAY: Duration = Duration::from_secs(60);
/// Settings key of the sidebar state: `"closed"` shows the icon rail.
pub(crate) const SIDEBAR_KEY: &str = "sidebar";
/// A window below this width (px) shows the icon rail in place of the sidebar.
pub const NARROW: f32 = 1000.;

pub fn is_narrow(window: &Window) -> bool {
    window.viewport_size().width < px(NARROW)
}

/// Navigation context published by the workspace for child views (such as the
/// standalone reading pane's back breadcrumb).
#[derive(Clone, Default)]
pub struct NavContext {
    pub back_label: Option<SharedString>,
}

impl gpui_kit::Global for NavContext {}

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
        KeyBinding::new("f5", SyncNow, None),
        KeyBinding::new("ctrl-j", ToggleActivity, None),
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
    sync: Entity<SyncWatch>,
    account: Entity<AccountBlock>,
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
    palette: Overlay<Palette>,
    /// The `Ctrl+Tab` recent-item switcher.
    recents: Overlay<Recents>,
    /// The opened activity tray.
    activity: Overlay<Activity>,
    sign_in: Overlay<SignIn>,
    appearance: Overlay<Appearance>,
    /// The "Merge all green" dialog.
    merge_batch: Overlay<MergeBatch>,
    /// `--open-menu`: menus shown at launch for screenshots.
    menu_preview: Vec<Entity<PopupMenu>>,
    /// What a bench run draws over the app (`bench/scene.rs`).
    bench_scene: Option<AnyView>,
    /// When the user left for another window; `None` while this one is active.
    left_at: Option<Instant>,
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

        let sync = cx.new(|cx| SyncWatch::new(store.clone(), cx));
        let ws = cx.weak_entity();
        let account = cx.new(|cx| AccountBlock::new(ws, store.clone(), sync.clone(), cx));
        let drafts = store.read(cx).drafts().clone();
        let subscriptions = vec![
            cx.subscribe_in(&sync, window, |this, _, ev: &SyncEvent, window, cx| match ev {
                SyncEvent::SignIn => this.open_sign_in(window, cx),
                SyncEvent::Switch(store) => this.switch_to(store.clone(), window, cx),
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
            cx.observe_window_activation(window, Self::on_activation),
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
            sync,
            account,
            pinned: Vec::new(),
            inbox_unread: 0,
            sidebar_open,
            narrow_open: false,
            window_width: window.viewport_size().width,
            save_layout,
            palette: Default::default(),
            recents: Default::default(),
            activity: Default::default(),
            sign_in: Default::default(),
            appearance: Default::default(),
            merge_batch: Default::default(),
            menu_preview: Vec::new(),
            bench_scene: None,
            left_at: None,
            _save_task: None,
            _subscriptions: subscriptions,
        };
        this.load_pinned(cx);
        this.load_inbox_unread(cx);
        on_close(window, cx);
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

    /// Back after a while: run what is due, and fetch the item on show.
    fn on_activation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if !window.is_window_active() {
            self.left_at.get_or_insert(now);
        } else if self.left_at.take().is_some_and(|left| now - left >= AWAY) {
            self.store.read(cx).sync().wake();
            crate::views::look(&self.nav.active_entry().view, false, cx);
        }
    }

    /// F5: every source, and the item on show.
    fn on_sync_now(&mut self, _: &SyncNow, _: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let engine = store.sync().clone();
        let asked = store.try_run(cx, async move { engine.sync_now().await });
        let store = self.store.clone();
        cx.spawn(async move |_, cx| {
            if let Err(e) = asked.await {
                cx.update(|cx| Store::notice(&store, format!("Cannot sync now: {e}"), cx));
            }
        })
        .detach();
        crate::views::look(&self.nav.active_entry().view, true, cx);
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

    /// A dialog is open. Another one waits for it, except the automatic
    /// sign-in prompt: `SyncWatch` sends that only once.
    fn dialog_open(&self) -> bool {
        self.sign_in.is_open() || self.appearance.is_open() || self.merge_batch.is_open()
    }

    /// Close the palette, the recent items or the tray, whichever is open.
    fn close_popups(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_open() {
            self.close_palette(window, cx);
        }
        if self.recents.is_open() {
            self.close_recents(window, cx);
        }
        if self.activity.is_open() {
            self.close_activity(window, cx);
        }
    }

    /// Give the focus back to `focus`, or to the active view, after an
    /// overlay closed.
    fn focus_back(&self, focus: Option<FocusHandle>, window: &mut Window, cx: &mut Context<Self>) {
        match focus {
            Some(focus) => window.focus(&focus, cx),
            None => self.focus_active(window, cx),
        }
        cx.notify();
    }

    fn open_recents(&mut self, step_back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let was_open = self.recents.is_open();
        self.close_popups(window, cx);
        if was_open || self.dialog_open() {
            return;
        }
        let items = self.nav.recent_items(cx);
        if items.is_empty() {
            return;
        }
        let focus = window.focused(cx);
        let recents = cx.new(|cx| Recents::new(items, step_back, window, cx));
        let events = cx.subscribe_in(&recents, window, Self::on_recents_event);
        self.recents.show(recents, focus, events);
        cx.notify();
    }

    fn close_recents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.recents.close();
        self.focus_back(focus, window, cx);
    }

    fn on_recents_event(&mut self, _: &Entity<Recents>, event: &RecentsEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            RecentsEvent::Dismiss => self.close_recents(window, cx),
            RecentsEvent::Open(view_ref) => {
                self.recents.close();
                self.open(view_ref.clone(), window, cx);
            }
        }
    }

    /// Open the activity tray, or close it.
    pub(crate) fn toggle_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_open = self.activity.is_open();
        self.close_popups(window, cx);
        if !was_open {
            self.show_activity(window.focused(cx), window, cx);
        }
    }

    /// Open the activity tray from the account menu, which has the focus and
    /// closes.
    pub(crate) fn open_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popups(window, cx);
        self.show_activity(None, window, cx);
    }

    fn show_activity(&mut self, focus: Option<FocusHandle>, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open() {
            return;
        }
        let tray = cx.new(|cx| Activity::new(self.sync.clone(), window, cx));
        let events = cx.subscribe_in(&tray, window, |this, _, _: &ActivityClosed, window, cx| this.close_activity(window, cx));
        self.activity.show(tray, focus, events);
        cx.notify();
    }

    fn close_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.activity.close();
        self.focus_back(focus, window, cx);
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
        let was_open = self.palette.is_open();
        self.close_popups(window, cx);
        if was_open {
            return;
        }
        let focus = window.focused(cx);
        let auth = self.sync.read(cx).auth().cloned();
        let palette = cx.new(|cx| Palette::new(self.store.clone(), &self.pinned, auth.as_ref(), window, cx));
        let events = cx.subscribe_in(&palette, window, Self::on_palette_event);
        self.palette.show(palette, focus, events);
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

    /// Show the sign-in dialog (once [`SyncWatch`] has read the sign-in state).
    fn open_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_sign_in_with(true, window, cx);
    }

    fn open_sign_in_with(&mut self, remember_focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auth) = self.sync.read(cx).auth().cloned() else { return };
        // "Add account…" waits for an open dialog, the automatic prompt does not.
        if self.sign_in.is_open() || (!remember_focus && self.dialog_open()) {
            return;
        }
        self.close_popups(window, cx);
        let focus = remember_focus.then(|| window.focused(cx)).flatten();
        let dialog = cx.new(|cx| SignIn::new(self.store.clone(), auth, window, cx));
        let events = cx.subscribe_in(&dialog, window, |this, dialog, ev: &SignInEvent, window, cx| {
            dialog.update(cx, |dialog, _| dialog.cancel());
            let focus = this.sign_in.close();
            this.focus_back(focus, window, cx);
            if let SignInEvent::Done { switch: Some(store) } = ev {
                this.switch_to(store.clone(), window, cx);
            }
        });
        self.sign_in.show(dialog, focus, events);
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
        if system && !self.appearance.is_open() {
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

    pub(crate) fn show_scene(&mut self, scene: Option<AnyView>, cx: &mut Context<Self>) {
        self.bench_scene = scene;
        cx.notify();
    }

    /// Show the "Appearance…" dialog (from the rail's theme menu or Ctrl+K).
    pub(crate) fn open_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open() {
            return;
        }
        self.close_popups(window, cx);
        let focus = window.focused(cx);
        let dialog = cx.new(|cx| Appearance::new(self.store.clone(), window, cx));
        let events = cx.subscribe_in(&dialog, window, |this, _, _: &AppearanceEvent, window, cx| {
            let focus = this.appearance.close();
            this.focus_back(focus, window, cx);
        });
        self.appearance.show(dialog, focus, events);
        cx.notify();
    }

    /// Step the font size (`None`: back to the default) and save it as
    /// `font_size`. While the Appearance dialog is open its choice changes
    /// instead: Done saves it, Cancel puts it back.
    pub(crate) fn step_font_size(&mut self, bigger: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.appearance.view().cloned() {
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
        self.store.read(cx).save_settings(vec![("font_size", Some(size.to_string()))], cx);
    }

    /// The open "Appearance…" dialog, if any.
    pub(crate) fn appearance(&self) -> Option<&Entity<Appearance>> {
        self.appearance.view()
    }

    fn on_open_merge_batch(&mut self, action: &OpenMergeBatch, window: &mut Window, cx: &mut Context<Self>) {
        self.open_merge_batch(action.0.clone(), window, cx);
    }

    /// Show the "Merge all green" dialog for `ids`.
    pub(crate) fn open_merge_batch(&mut self, ids: Vec<fl_types::IssueId>, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open() {
            return;
        }
        self.close_popups(window, cx);
        let focus = window.focused(cx);
        let dialog = cx.new(|cx| MergeBatch::new(self.store.clone(), ids, window, cx));
        let events = cx.subscribe_in(&dialog, window, |this, _, _: &MergeBatchEvent, window, cx| {
            let focus = this.merge_batch.close();
            this.focus_back(focus, window, cx);
        });
        self.merge_batch.show(dialog, focus, events);
        cx.notify();
    }

    /// The open "Merge all green" dialog, if any.
    #[cfg(test)]
    pub(crate) fn merge_batch(&self) -> Option<&Entity<MergeBatch>> {
        self.merge_batch.view()
    }

    /// Hide the palette and give focus back to where it came from.
    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.palette.close();
        self.focus_back(focus, window, cx);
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
                    let result = task.await;
                    cx.update(|cx| match result {
                        Ok(_) => Store::emit_changed(&store, Scope::VIEWS, cx),
                        Err(e) => Store::notice(&store, format!("Cannot delete the view: {e:#}"), cx),
                    });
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
        self.store.read(cx).save_settings(vec![("theme", value)], cx);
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
        let value = (!self.sidebar_open).then(|| "\"closed\"".to_owned());
        self.store.read(cx).save_settings(vec![(SIDEBAR_KEY, value)], cx);
    }

    #[cfg(test)]
    pub(crate) fn sidebar_open(&self) -> bool {
        self.sidebar_open
    }

    pub(crate) fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.sync.update(cx, |sync, cx| sync.sign_out(cx));
    }

    fn on_sign_out(&mut self, _: &SignOut, _: &mut Window, cx: &mut Context<Self>) {
        self.sign_out(cx);
    }

    /// Remove the account on screen (D6): ask first, naming what is not
    /// sent yet, then switch to another account and delete this one's
    /// token, database and clones. After the only account, an empty
    /// signed-out one shows.
    pub(crate) fn remove_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let login = Accounts::login_of(&self.store, cx).unwrap_or_else(|| "this account".to_owned());
        let unsent = store.db().read(fl_sync::queue::unsent).unwrap_or(0);
        let drafts = store.drafts().read(cx).unsent().warning();
        let mut detail = format!("Forkline deletes {login}'s cached data, clones and sign-in from this computer.");
        if unsent > 0 {
            let actions = if unsent == 1 { "1 action".to_owned() } else { format!("{unsent} actions") };
            detail.push_str(&format!(" {actions} not sent to GitHub yet will be lost."));
        }
        if let Some(drafts) = drafts {
            detail.push_str(&format!(" {drafts}, lost too."));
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
            Ok(next) => next,
            Err(e) => return Store::notice(&old, format!("Cannot remove the account: {e:#}"), cx),
        };
        // No flush or layout save: the account and its database go away.
        let save_layout = self.save_layout;
        // Not inside this workspace's update: the new one replaces it. The
        // old account leaves the list before the new workspace is built, so
        // its `SyncWatch` does not watch it.
        window.defer(cx, move |window, cx| {
            let only = next.is_none();
            if let Some(next) = next
                && let Err(e) = Accounts::activate(next, cx)
            {
                Store::notice(&old, format!("Cannot remove the account: {e:#}"), cx);
                return;
            }
            let task = Accounts::remove(old.clone(), cx);
            if !only {
                show_active(save_layout, window, cx);
            }
            window
                .spawn(cx, async move |cx| {
                    let result = task.await;
                    let _ = cx.update(|window, cx| {
                        let active = Accounts::active(cx);
                        // The empty account can open only once the files of
                        // the old one are gone.
                        if only && active != old {
                            show_active(save_layout, window, cx);
                        }
                        if let Err(e) = result {
                            // `remove` words the whole message.
                            Store::notice(&active, format!("{e:#}"), cx);
                        }
                    });
                })
                .detach();
        });
    }

    pub(crate) fn sync_watch(&self) -> &Entity<SyncWatch> {
        &self.sync
    }

    #[cfg(test)]
    pub(crate) fn activity(&self) -> Option<Entity<Activity>> {
        self.activity.view().cloned()
    }

    /// The sign-in state, once read.
    pub(crate) fn auth<'a>(&self, cx: &'a App) -> Option<&'a fl_types::AuthState> {
        self.sync.read(cx).auth()
    }

    /// Focus the active view.
    fn focus_active(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.nav.active_entry().focus, cx);
    }

    /// The active content view.
    #[cfg(test)]
    pub(crate) fn active_view(&self, _window: &Window, _cx: &App) -> Option<AnyView> {
        Some(self.nav.active_entry().view.clone())
    }

    #[cfg(test)]
    pub(crate) fn inbox_unread(&self) -> u32 {
        self.inbox_unread
    }

    /// The open sign-in dialog, if any.
    #[cfg(test)]
    pub(crate) fn sign_in(&self) -> Option<&Entity<SignIn>> {
        self.sign_in.view()
    }

    /// The open command palette, if any.
    #[cfg(test)]
    pub(crate) fn palette(&self) -> Option<&Entity<Palette>> {
        self.palette.view()
    }

    /// The open `Ctrl+Tab` recent-item switcher, if any.
    #[cfg(test)]
    pub(crate) fn recents(&self) -> Option<&Entity<Recents>> {
        self.recents.view()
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
            write_layout(self.store.read(cx).db(), &json);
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
                .spawn(async move { write_layout(&db, &json) })
                .await;
        }));
    }
}

/// Save the active view. A failed write is logged.
fn write_layout(db: &fl_db::Db, json: &str) {
    if let Err(e) = db.write(|c| layout::set_setting(c, NAV_KEY, json)) {
        eprintln!("forkline: cannot save the layout: {e:#}");
    }
}

/// Replace the window's root with a new workspace for the active account.
fn show_active(save_layout: bool, window: &mut Window, cx: &mut App) {
    window.replace_root(cx, |window, cx| {
        let ws = cx.new(|cx| Workspace::new(save_layout, window, cx));
        gpui_kit::component::Root::new(ws, window, cx)
    });
}

/// Set while Forkline has its icon in the system tray.
pub struct InTray;

impl Global for InTray {}

/// With the icon in the tray, closing the window only hides it: sync goes on
/// and what is written stays. Without it, nothing could show the window again
/// but a second launch, so closing quits.
fn on_close(window: &mut Window, cx: &App) {
    window.on_window_should_close(cx, |window, cx| {
        if !cx.has_global::<InTray>() {
            return may_quit(window, cx);
        }
        if let Some(hwnd) = theme::hwnd(window) {
            fl_win::hide(hwnd);
        }
        false
    });
}

/// Bring the window up, also a hidden or a minimized one. Windows does not
/// always bring a window to the front that is still hidden, so it is shown
/// first, in a task: outside of this update. GPUI activates it in a task too,
/// and opens a prompt in one, and they run in this order.
pub fn show(window: &Window, cx: &App) {
    if let Some(hwnd) = theme::hwnd(window) {
        cx.spawn(async move |_| fl_win::show(hwnd)).detach();
    }
    window.activate_window();
}

/// Set while the quit warning is open.
struct QuitWarning;

impl Global for QuitWarning {}

/// Whether the window may close for good now (the app quits with its last
/// one). Unsent inline comments and replies live in memory only: with some of
/// them this asks first, and "Quit" closes the window.
pub fn may_quit(window: &mut Window, cx: &mut App) -> bool {
    let Some(unsent) = Accounts::unsent(cx).warning() else { return true };
    show(window, cx);
    if !cx.has_global::<QuitWarning>() {
        cx.set_global(QuitWarning);
        let detail = format!("{unsent}. Quitting drops them.");
        let answer = window.prompt(PromptLevel::Warning, "Quit Forkline?", Some(&detail), &["Quit", "Cancel"], cx);
        window
            .spawn(cx, async move |cx| {
                let quit = answer.await == Ok(0);
                let _ = cx.update(|window, cx| {
                    cx.remove_global::<QuitWarning>();
                    if quit {
                        window.remove_window();
                    }
                });
            })
            .detach();
    }
    false
}

impl Workspace {
    /// The sidebar or the rail, in a box whose width eases to its own: the
    /// sidebar is clipped while the box grows, the rail sits at the left of a
    /// shrinking box.
    fn navigation(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.window_width != window.viewport_size().width {
            self.window_width = window.viewport_size().width;
            self.narrow_open = false;
        }
        let active = self.nav.active.clone();
        let draft_prs = self.store.read(cx).drafts().read(cx).prs();
        let sidebar = self.shows_sidebar();
        let tray_open = self.activity.is_open();
        self.account.update(cx, |account, _| (account.rail, account.tray_open) = (!sidebar, tray_open));
        let nav = Nav {
            ws: &cx.entity(),
            active: &active,
            inbox_unread: self.inbox_unread,
            pinned: &self.pinned,
            draft_prs: &draft_prs,
            account: &self.account,
        };
        let (nav, width) = if sidebar {
            (sidebar::render(&nav, cx).into_any_element(), scaled(SIDEBAR_WIDTH).to_pixels(window.rem_size()))
        } else {
            (rail::render(&nav, cx).into_any_element(), px(RAIL_WIDTH))
        };
        let width = motion::ease_to("nav-width", f32::from(width), motion::SIDEBAR, window, cx);
        cx.set_global(NavWidth(width));
        div()
            .id("nav")
            .test_support()
            .w(px(width))
            .h_full()
            .flex_none()
            .overflow_hidden()
            .child(nav)
            .into_any_element()
    }

    /// The active view. One item or page fills a sheet; a list sits on the
    /// frame (and has a sheet for its reading pane).
    fn main_pane(&self, cx: &App) -> impl IntoElement + use<> {
        let view = self.nav.active_entry().view.clone();
        let id = ElementId::NamedInteger("view-enter".into(), view.entity_id().as_u64());
        let content = match self.nav.active {
            ViewRef::Repo { .. } | ViewRef::Issue { .. } | ViewRef::Pr { .. } | ViewRef::Settings => sheet(view, cx.palette()),
            _ => div().size_full().child(view),
        };
        motion::fade_in(id, content, motion::TAB)
    }

    /// The palette, the recent items and the dialogs. They draw while they
    /// enter and, after closing, while they exit (as an inert copy).
    fn overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let dim = cx.palette().backdrop;
        let (menu, dialog) = (motion::MENU, motion::DIALOG);
        let close_palette = cx.processor(|this, _: (), window, cx| this.close_palette(window, cx));
        let close_recents = cx.processor(|this, _: (), window, cx| this.close_recents(window, cx));
        let close_activity = cx.processor(|this, _: (), window, cx| this.close_activity(window, cx));
        let palette = self.palette.sample("palette", menu, window, cx);
        let recents = self.recents.sample("recents", menu, window, cx);
        let activity = self.activity.sample("activity", menu, window, cx);
        // Beside the avatar of the rail, or over the account in the sidebar.
        let (left, bottom) = match self.shows_sidebar() {
            true => (10., px(14.) + scaled(ACCOUNT_ROW).to_pixels(window.rem_size())),
            false => (RAIL_WIDTH - 4., px(12.)),
        };
        let sign_in = self.sign_in.sample("sign-in", dialog, window, cx);
        let merge_batch = self.merge_batch.sample("merge-batch", dialog, window, cx);
        let appearance = self.appearance.sample("appearance", dialog, window, cx);
        [
            palette.map(|o| o.popup("palette-backdrop", move |window, cx| close_palette((), window, cx))),
            recents.map(|o| o.popup("recents-backdrop", move |window, cx| close_recents((), window, cx))),
            activity.map(|o| o.corner("activity-backdrop", left, bottom, move |window, cx| close_activity((), window, cx))),
            sign_in.map(|o| o.dialog("signin-backdrop", 120., Some(dim))),
            merge_batch.map(|o| o.dialog("merge-batch-backdrop", 96., Some(dim))),
            // Not dimmed: the app behind it shows each change live.
            appearance.map(|o| o.dialog("appearance-backdrop", 48., None)),
            motion::closing_menu(cx),
            self.previewed_menus(),
            self.bench_scene.clone().map(|scene| deferred(scene).with_priority(3).into_any_element()),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The `--open-menu` menus, with the same enter motion as a menu opened by
    /// its button.
    fn previewed_menus(&self) -> Option<AnyElement> {
        let menus = self.menu_preview.iter().map(|menu| {
            let id = ElementId::NamedInteger("menu-enter".into(), menu.entity_id().as_u64());
            motion::enter(id, div().child(menu.clone()), motion::MENU, 6.)
        });
        let row = h_flex().absolute().top(px(48.)).left(px(64.)).gap(px(12.)).items_start().children(menus);
        (!self.menu_preview.is_empty()).then(|| deferred(row).with_priority(3).into_any_element())
    }

    /// The workspace's actions and the mouse's back / forward buttons.
    fn with_actions(root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        root.key_context("Workspace")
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
            .on_action(cx.listener(Self::on_sync_now))
            .on_action(cx.listener(|this, _: &ToggleActivity, window, cx| this.toggle_activity(window, cx)))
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
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nav_state = self.nav.nav_state();
        cx.set_global(NavContext { back_label: nav_state.back_label.clone() });
        self.store.read(cx).sync().show_repo(self.nav.active.repo_id());
        let nav = self.navigation(window, cx);
        let main_pane = self.main_pane(cx);
        let overlays = self.overlays(window, cx);
        let p = *cx.palette();
        Self::with_actions(v_flex().id("workspace"), cx)
            .size_full()
            .bg(p.surface)
            .text_color(p.text)
            .text_body()
            .child(crate::titlebar::render(nav_state, self.shows_sidebar(), cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(nav)
                    .child(div().flex_1().min_w_0().h_full().child(main_pane)),
            )
            .children(overlays)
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

    /// The Back label comes from the history, not from the database, also when
    /// that page is no longer cached.
    #[gpui_kit::test]
    fn the_back_label_needs_no_database_read(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open_seeded(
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
                ws.open(ViewRef::Pr { id: 7 }, window, cx);
                ws.open(ViewRef::Home, window, cx);
                ws.nav.cache.retain(|c| c.view_ref != ViewRef::Pr { id: 7 });
                // No change event: only a read while drawing would see it.
                ws.store.read(cx).db().write(|c| c.execute("UPDATE issues SET title = 'other'", [])).unwrap();
            });
            window.render_frame(cx);
            assert_eq!(cx.global::<NavContext>().back_label.as_deref(), Some("#42 ship stream"));
        })
        .unwrap();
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
