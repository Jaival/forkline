//! The workspace's navigation: the active view, the cached views, back/forward
//! history and the recent items.

use fl_db::queries::{issue, repo};
use gpui_kit::{AnyView, App, Entity, FocusHandle, SharedString, Window};

use crate::recents::RecentItem;
use crate::store::Store;
use crate::view_ref::ViewRef;
use crate::{titlebar, views as app_views};

const MAX_CACHE: usize = 16;
const MAX_HISTORY: usize = 64;
const MAX_RECENTS: usize = 12;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct SavedNav {
    pub view: ViewRef,
    #[serde(default)]
    pub flat: bool,
}

/// One cached view in tab-free mode: keeps scroll, filter, and reading state
/// across recent switches without drawing a tab strip.
pub struct CachedView {
    pub view_ref: ViewRef,
    pub view: AnyView,
    pub focus: FocusHandle,
    repo_name: Option<String>,
    item: Option<issue::TabLabel>,
}

impl CachedView {
    pub fn title(&self) -> SharedString {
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

/// One step of the back / forward history. The label is kept here, so the title
/// bar needs no database read when the view is no longer cached.
struct Visit {
    view_ref: ViewRef,
    label: SharedString,
}

/// Tab-free workspace navigation: one active view, an LRU view cache, back/forward
/// history, and an MRU list for the `Ctrl+Tab` switcher.
pub struct SingleNav {
    store: Entity<Store>,
    pub cache: Vec<CachedView>,
    pub active: ViewRef,
    history: Vec<Visit>,
    history_ix: usize,
    recents: Vec<ViewRef>,
}

impl SingleNav {
    pub fn new(store: Entity<Store>, initial: ViewRef, flat: bool, window: &mut Window, cx: &mut App) -> Self {
        let built = app_views::build(&store, &initial, flat, window, cx);
        let (repo_name, item) = resolve_labels(&store, &initial, cx);
        let entry = CachedView {
            view_ref: initial.clone(),
            view: built.view,
            focus: built.focus,
            repo_name,
            item,
        };
        let visit = Visit { view_ref: initial.clone(), label: entry.title() };
        Self {
            store,
            cache: vec![entry],
            active: initial.clone(),
            history: vec![visit],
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

    pub fn open(&mut self, view_ref: ViewRef, window: &mut Window, cx: &mut App) -> FocusHandle {
        let ix = self.ensure(&view_ref, false, window, cx);
        if self.history.get(self.history_ix).is_none_or(|v| v.view_ref != view_ref) {
            self.history.truncate(self.history_ix + 1);
            self.history.push(Visit { view_ref: view_ref.clone(), label: self.cache[ix].title() });
            if self.history.len() > MAX_HISTORY {
                self.history.remove(0);
            }
            self.history_ix = self.history.len() - 1;
        }
        self.show(ix, cx)
    }

    /// Make the cached view `ix` the active one.
    fn show(&mut self, ix: usize, cx: &mut App) -> FocusHandle {
        self.active = self.cache[ix].view_ref.clone();
        self.touch_recent(&self.active.clone());
        app_views::look(&self.cache[ix].view, false, cx);
        self.cache[ix].focus.clone()
    }

    pub fn go_to(&mut self, view_ref: ViewRef, window: &mut Window, cx: &mut App) -> (FocusHandle, AnyView) {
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

    pub fn go_back(&mut self, window: &mut Window, cx: &mut App) -> Option<FocusHandle> {
        if self.history_ix == 0 {
            return None;
        }
        self.history_ix -= 1;
        let target = self.history[self.history_ix].view_ref.clone();
        let ix = self.ensure(&target, false, window, cx);
        Some(self.show(ix, cx))
    }

    pub fn go_forward(&mut self, window: &mut Window, cx: &mut App) -> Option<FocusHandle> {
        if self.history_ix + 1 >= self.history.len() {
            return None;
        }
        self.history_ix += 1;
        let target = self.history[self.history_ix].view_ref.clone();
        let ix = self.ensure(&target, false, window, cx);
        Some(self.show(ix, cx))
    }

    pub fn set_view_ref(&mut self, new_ref: ViewRef, cx: &mut App) {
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
            if let Some(visit) = self.history.get_mut(self.history_ix) {
                *visit = Visit { view_ref: new_ref.clone(), label: entry.title() };
            }
        }
        self.recents.retain(|r| r != &old && r != &new_ref);
        self.recents.insert(0, new_ref.clone());
        self.recents.truncate(MAX_RECENTS);
        self.active = new_ref;
    }

    pub fn reload_labels(&mut self, cx: &App) {
        for entry in &mut self.cache {
            entry.reload_labels(&self.store, cx);
            for visit in self.history.iter_mut().filter(|v| v.view_ref == entry.view_ref) {
                visit.label = entry.title();
            }
        }
    }

    pub fn flush_all(&self, cx: &mut App) {
        for entry in &self.cache {
            app_views::flush(&entry.view, cx);
        }
    }

    pub fn active_entry(&self) -> &CachedView {
        self.cache.iter().find(|c| c.view_ref == self.active).unwrap_or(&self.cache[0])
    }

    fn can_back(&self) -> bool {
        self.history_ix > 0
    }

    fn can_forward(&self) -> bool {
        self.history_ix + 1 < self.history.len()
    }

    pub fn nav_state(&self) -> titlebar::NavState {
        let label = |ix: usize| self.history.get(ix).map(|v| v.label.clone());
        let back_label = self.history_ix.checked_sub(1).and_then(label);
        let forward_label = label(self.history_ix + 1);
        titlebar::NavState {
            can_back: self.can_back(),
            can_forward: self.can_forward(),
            back_label,
            forward_label,
        }
    }

    pub fn recent_items(&self, cx: &App) -> Vec<RecentItem> {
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

    pub fn dump(&self, cx: &App) -> SavedNav {
        let flat = app_views::flat_of(&self.active_entry().view, cx).unwrap_or(false);
        SavedNav { view: self.active.clone(), flat }
    }
}
