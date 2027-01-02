//! `--bench <out.json>`: run a scripted scenario on local data, write timings,
//! quit. `fl-bench gpui` starts the app, then checks the report against
//! `bench/budgets-gpui.json`.
//!
//! Views call [`ready`] once their rows are on screen; the first call for a
//! key records when that frame was painted. G1 areas add their scenario
//! steps to [`run`].
//!
//! Steps: launch (`inbox_painted`), tab switch (`switch_tab_ms`), the other
//! queues (`*_painted`), open a cached item in the reading pane
//! (`open_cached_item_ms`: `j` in the Inbox until the item is painted), filter
//! the Issues queue with 20 `/` queries (`search_p95_ms`: p95 of change ->
//! first filtered page painted, 10 rounds after one warm-up round), scroll
//! the 10k-line diff (`diff_scroll_fps`: the Files tab of the fake PR
//! `tune-generated`, `diff::ScrollDown` every frame for two seconds), scroll
//! a Conversation tab (`conversation_scroll_fps`: the fake PR with the most
//! comments, 40 px a frame down and back up for two seconds), open each
//! step 7 view once (`open_<key>_ms`: open -> `<key>_painted`; no budget
//! yet), run each transition of `motion.rs` (`anim_<name>_fps`: frames per
//! second while it plays in and, for dialogs, the palette and menus, out;
//! 6 runs each; `animation_fps`, the budget, is the
//! lowest; `line`, `row` and `swap` are drawn by `bench/scene.rs` over the
//! conversation, the Inbox and the 10k-line diff; `hold_j` holds `j` in a list
//! of 10,000 rows), switch to the second
//! account if the data has one (`account_switch_ms`: switch -> first frame of
//! the new workspace; no budget). `FORKLINE_REDUCE_MOTION=1` runs the same
//! steps with every transition off, for A/B runs.
//!
//! The report also keeps each frame's interval of the fps steps, except
//! hover, under `frames` (`anim_<name>`, `diff_scroll`, `*_scroll`);
//! `fl-bench` ignores it. A `-1` in an `anim_` run marks where the exit
//! starts.

mod scene;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::diff::DiffState;
use fl_types::QueueKind;
use gpui_kit::{AnyView, App, AppContext as _, AsyncWindowContext, Entity, Focusable as _, Global, ListState, Window, px};
use rusqlite::OptionalExtension as _;
use serde::Serialize;

use self::scene::{Kind, Scene};
use crate::view_ref::ViewRef;
use crate::workspace::Workspace;

const TAB_SWITCH_SAMPLES: usize = 20;
const OPEN_ITEM_SAMPLES: usize = 20;
/// Frames to wait for an item; a row without a cached item never paints one.
const OPEN_ITEM_MAX_FRAMES: usize = 60;
/// The `/` queries of the search step: the set of `fl-search`'s
/// `queue_filter_bench` example.
const SEARCH_QUERIES: &[&str] = &[
    "fixture", "fixture item", "project 42", "gener", "fix*", "PR #7", "is:pr fixture",
    "is:issue is:open fixture", "-is:pr fixture", "author:octocat fixture", "repo:forkline-demo/project-007",
    "repo:forkline-demo/project-007 is:pr item", "is:pr", "author:octocat is:open", "label:bug fixture",
    "assignee:octocat", "fixture -generated", "\"local data\" project", "NEAR( AND \" * -", "zzzznomatch",
];
/// Round 0 warms the caches and is dropped.
const SEARCH_ROUNDS: usize = 11;
/// The fake-data PR whose diff changes every tenth line of a 10k-line file
/// (`fl-fake/src/git.rs`).
const BIG_DIFF_HEAD_REF: &str = "tune-generated";
const DIFF_LOAD_MAX_MS: f64 = 15_000.;
const DIFF_SCROLL_MS: f64 = 2_000.;
/// `diff::ScrollDown` moves 1.5 rem (24 px); two per frame, like the Tauri
/// bench's 40 px per frame.
const SCROLLS_PER_FRAME: usize = 2;
/// Frames to wait for a Conversation tab to show its entries.
const CONVERSATION_LOAD_MAX_FRAMES: usize = 120;
const CONVERSATION_SCROLL_MS: f64 = 2_000.;
const CONVERSATION_SCROLL_PX: f32 = 40.;
/// Runs of each transition in the animation step.
const ANIM_RUNS: usize = 6;
/// The hover sweep: mouse moves over the Inbox rows, one per frame.
const HOVER_SWEEP_MS: f64 = 1_000.;
const HOVER_STEP_PX: f32 = 7.;
/// `j` held: the rows of the list, how long, and the time between two presses.
const HOLD_ROWS: usize = 10_000;
const HOLD_MS: f64 = 1_500.;
const KEY_REPEAT_MS: f64 = 33.;

#[derive(Default, Serialize)]
struct Report {
    /// Wall clock (unix ms) of named moments, e.g. `inbox_painted`.
    marks: BTreeMap<String, f64>,
    /// One aggregate value per budget key, e.g. `switch_tab_ms` (median).
    durations: BTreeMap<String, Vec<f64>>,
    /// Per-frame intervals (ms) of the fps steps except hover, one list per
    /// run, e.g.
    /// `anim_palette` or `diff_scroll`: shows whether a low fps is a few
    /// long frames or every frame a little slower.
    frames: BTreeMap<String, Vec<Vec<f64>>>,
}

struct Bench {
    out: PathBuf,
    report: Report,
    /// The last diff on screen, for the scroll step.
    diff: Option<Entity<DiffState>>,
    /// The last Issues list view built, for the search step.
    issues: Option<AnyView>,
    /// The list of the last Conversation tab filled, for its scroll step.
    conversation: Option<ListState>,
}

impl Global for Bench {}

pub fn epoch_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// `early`: startup moments before the app existed, so the report shows where
/// launch time goes.
pub fn init(out: PathBuf, early: &[(&str, f64)], cx: &mut App) {
    let mut report = Report::default();
    for (name, ms) in early {
        report.marks.insert((*name).into(), *ms);
    }
    report.marks.insert("app_init".into(), epoch_ms());
    cx.set_global(Bench { out, report, diff: None, issues: None, conversation: None });
}

/// Record a startup phase (e.g. `store_ready`), once. No-op outside bench
/// mode.
pub fn mark(name: &str, cx: &mut App) {
    if cx.has_global::<Bench>() {
        // The first one: a switch builds a second workspace.
        cx.global_mut::<Bench>().report.marks.entry(name.into()).or_insert_with(epoch_ms);
    }
}

/// A view's rows for `key` are rendered: mark `<key>_painted` after this frame.
/// No-op outside bench mode and after the first call per key.
pub fn ready(key: &'static str, window: &Window, cx: &App) {
    let Some(bench) = cx.try_global::<Bench>() else { return };
    let mark = format!("{key}_painted");
    if bench.report.marks.contains_key(&mark) {
        return;
    }
    window.on_next_frame(move |_, cx| {
        cx.global_mut::<Bench>().report.marks.entry(mark).or_insert_with(epoch_ms);
    });
}

/// A queue list view was built: keep the Issues one for the search and
/// `hold_j` steps.
/// No-op outside bench mode.
pub fn list_built(kind: QueueKind, view: AnyView, cx: &mut App) {
    if kind == QueueKind::Issues && cx.has_global::<Bench>() {
        cx.global_mut::<Bench>().issues = Some(view);
    }
}

/// A Files tab shows `diff`: mark `diff_painted` and keep it for the scroll
/// step. No-op outside bench mode.
pub fn diff_shown(diff: &Entity<DiffState>, window: &Window, cx: &mut App) {
    let Some(bench) = cx.try_global::<Bench>() else { return };
    if bench.diff.as_ref() != Some(diff) {
        cx.global_mut::<Bench>().diff = Some(diff.clone());
    }
    ready("diff", window, cx);
}

/// A Conversation tab was filled: keep its list for the scroll step. No-op
/// outside bench mode.
pub fn conversation_shown(state: &ListState, cx: &mut App) {
    if cx.has_global::<Bench>() {
        cx.global_mut::<Bench>().conversation = Some(state.clone());
    }
}

/// Wait until a frame with the current changes has been painted.
async fn painted(cx: &mut AsyncWindowContext) {
    let (tx, rx) = async_channel::bounded::<()>(1);
    let _ = cx.update(|window, _| {
        window.refresh();
        window.on_next_frame(move |_, _| {
            let _ = tx.try_send(());
        });
    });
    let _ = rx.recv().await;
}

fn median(mut xs: Vec<f64>) -> f64 {
    xs.sort_by(f64::total_cmp);
    xs[xs.len() / 2]
}

/// The scripted scenario. Runs once the first frame is up, then quits.
pub async fn run(ws: Entity<Workspace>, mut cx: AsyncWindowContext) {
    // The dock shows the first tab's content a few frames after the window
    // opens. Wait for the launch view itself, or the next step hides it
    // before it ever rendered.
    loop {
        painted(&mut cx).await;
        let done = cx.update(|_, cx| cx.global::<Bench>().report.marks.contains_key("inbox_painted"));
        if !matches!(done, Ok(false)) {
            break;
        }
    }

    // Tab switch: two open tabs, alternate, time change -> painted frame.
    let _ = cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open(ViewRef::Pulls { repo_id: None }, window, cx)));
    painted(&mut cx).await;
    let mut samples = Vec::with_capacity(TAB_SWITCH_SAMPLES);
    for i in 0..TAB_SWITCH_SAMPLES {
        let target = if i % 2 == 0 { ViewRef::Inbox } else { ViewRef::Pulls { repo_id: None } };
        let start = epoch_ms();
        let _ = cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open(target, window, cx)));
        painted(&mut cx).await;
        samples.push(epoch_ms() - start);
    }

    // Views not in the switch loop: record their `*_painted` marks.
    for view in [ViewRef::Issues { repo_id: None }, ViewRef::Reviews] {
        let _ = cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open(view, window, cx)));
        painted(&mut cx).await;
    }

    // Open a cached item: select the next Inbox row, time until the reading
    // pane painted it. The store is read-only, so the run is repeatable.
    let _ = cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open(ViewRef::Inbox, window, cx)));
    painted(&mut cx).await;
    let mut opens = Vec::with_capacity(OPEN_ITEM_SAMPLES);
    for _ in 0..OPEN_ITEM_SAMPLES {
        let start = epoch_ms();
        let _ = cx.update(|window, cx| {
            cx.global_mut::<Bench>().report.marks.remove("item_painted");
            window.dispatch_action(Box::new(crate::views::SelectNext), cx);
        });
        for _ in 0..OPEN_ITEM_MAX_FRAMES {
            painted(&mut cx).await;
            let mark = cx.update(|_, cx| cx.global::<Bench>().report.marks.get("item_painted").copied());
            if let Ok(Some(at)) = mark {
                opens.push(at - start);
                break;
            }
        }
    }

    // The Inbox reading pane, beside its queue, shows the last item opened.
    let inbox_state = cx.update(|_, cx| cx.global::<Bench>().conversation.clone()).ok().flatten();
    let inbox_conversation_fps = match inbox_state {
        Some(state) if state.item_count() > 0 => Some(scroll_list("inbox_conversation", &state, &mut cx).await),
        _ => None,
    };

    let views = open_views(&ws, &mut cx).await;

    let search = search_p95(&ws, &mut cx).await;

    let mut anims = animations(&ws, &mut cx).await;
    anims.push(play_scene("row", Kind::Row, &ws, &mut cx).await);

    let conversation_fps = scroll_conversation(&ws, &mut cx).await;
    if conversation_fps.is_some() {
        anims.push(play_scene("line", Kind::Line, &ws, &mut cx).await);
    }

    if let Some(fps) = hold_j(&ws, &mut cx).await {
        anims.push(("hold_j", fps));
    }

    let fps = scroll_big_diff(&ws, &mut cx).await;
    if fps.is_some() {
        anims.push(play_scene("swap", Kind::Swap, &ws, &mut cx).await);
    }

    // Last: it replaces the workspace.
    let switch = switch_account(&ws, &mut cx).await;

    let _ = cx.update(|_, cx| {
        let bench = cx.global_mut::<Bench>();
        if let Some(fps) = fps {
            bench.report.durations.insert("diff_scroll_fps".into(), vec![fps]);
        }
        if let Some(fps) = conversation_fps {
            bench.report.durations.insert("conversation_scroll_fps".into(), vec![fps]);
        }
        if let Some(fps) = inbox_conversation_fps {
            bench.report.durations.insert("inbox_conversation_scroll_fps".into(), vec![fps]);
        }
        bench.report.durations.insert("switch_tab_ms".into(), vec![median(samples)]);
        if let Some(ms) = switch {
            bench.report.durations.insert("account_switch_ms".into(), vec![ms]);
        }
        if let Some(ms) = search {
            bench.report.durations.insert("search_p95_ms".into(), vec![ms]);
        }
        if !opens.is_empty() {
            bench.report.durations.insert("open_cached_item_ms".into(), vec![median(opens)]);
        }
        let lowest = anims.iter().map(|(_, fps)| *fps).fold(f64::INFINITY, f64::min);
        if lowest.is_finite() {
            bench.report.durations.insert("animation_fps".into(), vec![lowest]);
        }
        for (key, fps) in anims {
            bench.report.durations.insert(format!("anim_{key}_fps"), vec![fps]);
        }
        for (key, ms) in views {
            bench.report.durations.insert(format!("open_{key}_ms"), vec![ms]);
        }
        let json = serde_json::to_vec_pretty(&bench.report).expect("report serializes");
        if let Err(e) = std::fs::write(&bench.out, json) {
            eprintln!("forkline: cannot write {}: {e}", bench.out.display());
        }
        cx.quit();
    });
}

/// Switch to the second account, if the data has one (`accounts.json`):
/// switch -> the first frame of the new workspace (`account_switch_ms`).
async fn switch_account(ws: &Entity<Workspace>, cx: &mut AsyncWindowContext) -> Option<f64> {
    use crate::accounts::Accounts;
    if cx.update(|_, cx| Accounts::known(cx)).ok()? < 2 {
        return None;
    }
    // It opens in the background after the first frame; by now it is open.
    let mut other = None;
    for _ in 0..600 {
        other = cx.update(|_, cx| Accounts::others(ws.read(cx).store(), cx).into_iter().next()).ok()?;
        if other.is_some() {
            break;
        }
        painted(cx).await;
    }
    let (_, other) = other?;
    let start = epoch_ms();
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.switch_to(other, window, cx))).ok()?;
    // The switch replaces the root in a deferred step (a failed one never).
    for _ in 0..600 {
        painted(cx).await;
        let shown = cx.update(|window, cx| gpui_kit::component::Root::read(window, cx).view().clone()).ok()?;
        if shown.downcast::<Workspace>().ok().as_ref() != Some(ws) {
            return Some(epoch_ms() - start);
        }
    }
    None
}

/// Count frames for `ms` after a transition starts; (frames, elapsed ms),
/// and each frame's interval goes to `intervals`.
async fn frames_for(ms: f64, intervals: &mut Vec<f64>, cx: &mut AsyncWindowContext) -> (u32, f64) {
    let start = epoch_ms();
    let mut last = start;
    let mut frames = 0;
    while epoch_ms() - start < ms {
        painted(cx).await;
        let now = epoch_ms();
        intervals.push(now - last);
        last = now;
        frames += 1;
    }
    (frames, epoch_ms() - start)
}

fn record_frames(key: String, runs: Vec<Vec<f64>>, cx: &mut AsyncWindowContext) {
    let _ = cx.update(|_, cx| cx.global_mut::<Bench>().report.frames.insert(key, runs));
}

/// Frames per second while each transition plays: start it, count frames
/// for its duration, settle, [`ANIM_RUNS`] times.
async fn animations(ws: &Entity<Workspace>, cx: &mut AsyncWindowContext) -> Vec<(&'static str, f64)> {
    use crate::motion;
    type Start = fn(&Entity<Workspace>, usize, &mut Window, &mut App);
    let steps: [(&str, Duration, Start); 5] = [
        ("tab", motion::TAB, |ws, i, window, cx| {
            let target = if i % 2 == 0 { ViewRef::Pulls { repo_id: None } } else { ViewRef::Inbox };
            ws.update(cx, |ws, cx| ws.open(target, window, cx));
        }),
        ("sidebar", motion::SIDEBAR, |ws, _, window, cx| ws.update(cx, |ws, cx| ws.toggle_sidebar(window, cx))),
        ("dialog", motion::DIALOG, |ws, _, window, cx| ws.update(cx, |ws, cx| ws.open_appearance(window, cx))),
        ("palette", motion::MENU, |_, _, window, cx| window.dispatch_action(Box::new(crate::workspace::OpenPalette), cx)),
        ("menu", motion::MENU, |ws, _, window, cx| {
            let menus = crate::menu_preview::build("theme", ws, window, cx);
            ws.update(cx, |ws, cx| ws.preview_menus(menus, cx));
        }),
    ];
    let mut out = Vec::new();
    for (key, duration, start) in steps {
        let (mut frames, mut ms) = (0, 0.);
        let mut runs = Vec::with_capacity(ANIM_RUNS);
        for i in 0..ANIM_RUNS {
            let mut intervals = Vec::new();
            let _ = cx.update(|window, cx| start(ws, i, window, cx));
            let (f, t) = frames_for(duration.as_secs_f64() * 1000., &mut intervals, cx).await;
            frames += f;
            ms += t;
            // Close what opened (an even number of sidebar toggles and tab
            // switches leaves the layout as it was).
            let _ = cx.update(|window, cx| match key {
                "dialog" => window.dispatch_action(Box::new(crate::appearance::CancelAppearance), cx),
                "palette" => window.dispatch_action(Box::new(crate::workspace::OpenPalette), cx),
                "menu" => {
                    // The preview has no trigger: start the same exit copy a
                    // closed dropdown gets, where the preview drew it.
                    let menus = ws.update(cx, |ws, cx| ws.take_preview_menus(cx));
                    if let Some(menu) = menus.into_iter().next() {
                        let bounds = gpui_kit::Bounds::new(gpui_kit::point(px(64.), px(48.)), gpui_kit::size(px(160.), px(140.)));
                        crate::motion::start_menu_exit(menu, bounds, window, cx);
                    }
                }
                _ => {}
            });
            // The exit (dialogs, palette, menu), counted with the enter.
            if matches!(key, "dialog" | "palette" | "menu") {
                intervals.push(-1.); // exit starts
                let (f, t) = frames_for(duration.as_secs_f64() * 1000., &mut intervals, cx).await;
                frames += f;
                ms += t;
            }
            runs.push(intervals);
            for _ in 0..3 {
                painted(cx).await;
            }
        }
        record_frames(format!("anim_{key}"), runs, cx);
        out.push((key, f64::from(frames) * 1000. / ms));
    }
    out.push(("hover", hover_sweep(ws, cx).await));
    out
}

/// Frames per second of a [`Scene`] over what is on show, [`ANIM_RUNS`] times.
async fn play_scene(key: &'static str, kind: Kind, ws: &Entity<Workspace>, cx: &mut AsyncWindowContext) -> (&'static str, f64) {
    let scene = cx.new(|_| Scene::new(kind));
    ws.update(cx, |ws, cx| ws.show_scene(Some(scene.clone().into()), cx));
    painted(cx).await;
    let (mut frames, mut ms) = (0, 0.);
    let mut runs = Vec::with_capacity(ANIM_RUNS);
    for _ in 0..ANIM_RUNS {
        let mut intervals = Vec::new();
        scene.update(cx, |scene, cx| scene.next(cx));
        let (f, t) = frames_for(kind.duration().as_secs_f64() * 1000., &mut intervals, cx).await;
        frames += f;
        ms += t;
        runs.push(intervals);
        for _ in 0..3 {
            painted(cx).await;
        }
    }
    ws.update(cx, |ws, cx| ws.show_scene(None, cx));
    painted(cx).await;
    record_frames(format!("anim_{key}"), runs, cx);
    (key, f64::from(frames) * 1000. / ms)
}

/// Move the mouse (in-process events, no OS input) down the Inbox rows and
/// back, one step a frame; frames per second.
async fn hover_sweep(ws: &Entity<Workspace>, cx: &mut AsyncWindowContext) -> f64 {
    use gpui_kit::{Modifiers, MouseMoveEvent, PlatformInput, point};
    let _ = cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open(ViewRef::Inbox, window, cx)));
    for _ in 0..3 {
        painted(cx).await;
    }
    let (top, bottom) = (px(120.), px(720.));
    let mut y = top;
    let mut step = px(HOVER_STEP_PX);
    let mut frames = 0u32;
    let start = epoch_ms();
    while epoch_ms() - start < HOVER_SWEEP_MS {
        let _ = cx.update(|window, cx| {
            let event = MouseMoveEvent { position: point(px(360.), y), pressed_button: None, modifiers: Modifiers::default() };
            window.dispatch_event(PlatformInput::MouseMove(event), cx);
        });
        painted(cx).await;
        frames += 1;
        y += step;
        if y > bottom || y < top {
            step = -step;
        }
    }
    f64::from(frames) * 1000. / (epoch_ms() - start)
}

/// Hold `j` in a list of [`HOLD_ROWS`] rows, at the repeat rate of a
/// keyboard; frames per second. `None` when the list is empty.
async fn hold_j(ws: &Entity<Workspace>, cx: &mut AsyncWindowContext) -> Option<f64> {
    use crate::views::list_view::ListView;
    use crate::views::queue::SelectNext;
    let queue = cx
        .update(|window, cx| {
            ws.update(cx, |ws, cx| ws.open(ViewRef::Issues { repo_id: None }, window, cx));
            let list = cx.global::<Bench>().issues.clone()?.downcast::<ListView>().ok()?;
            let queue = list.read(cx).queue.clone();
            window.focus(&queue.read(cx).focus.clone(), cx);
            Some(queue)
        })
        .ok()??;
    // No list of the fake data is this long.
    if !queue.update(cx, |q, cx| q.fill(HOLD_ROWS, cx)) {
        return None;
    }
    painted(cx).await;
    let (mut frames, mut pressed) = (0u32, 0.);
    let mut intervals = Vec::new();
    let start = epoch_ms();
    while epoch_ms() - start < HOLD_MS {
        if epoch_ms() - pressed >= KEY_REPEAT_MS {
            pressed = epoch_ms();
            let _ = cx.update(|window, cx| window.dispatch_action(Box::new(SelectNext), cx));
        }
        let (f, _) = frames_for(1., &mut intervals, cx).await;
        frames += f;
    }
    let ms = epoch_ms() - start;
    record_frames("hold_j".into(), vec![intervals], cx);
    Some(f64::from(frames) * 1000. / ms)
}

/// Open each step 7 view in a new tab; time open -> its rows painted.
async fn open_views(ws: &Entity<Workspace>, cx: &mut AsyncWindowContext) -> Vec<(&'static str, f64)> {
    let repo_id = cx
        .update(|_, cx| {
            crate::accounts::Accounts::active(cx)
                .read(cx)
                .db()
                .read(|c| c.query_row("SELECT id FROM repos ORDER BY pinned DESC, id LIMIT 1", [], |r| r.get(0)).optional())
        })
        .ok()
        .and_then(Result::ok)
        .flatten()
        .unwrap_or(1);
    let views = [
        ("home", ViewRef::Home),
        ("repos", ViewRef::Repos),
        ("starred", ViewRef::Starred),
        ("explore", ViewRef::Explore),
        ("repo", ViewRef::Repo { repo_id }),
        ("search", ViewRef::Search { q: "fixture".into() }),
    ];
    let mut out = Vec::new();
    for (key, view) in views {
        let start = epoch_ms();
        let _ = cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open(view, window, cx)));
        let mark = format!("{key}_painted");
        for _ in 0..OPEN_ITEM_MAX_FRAMES {
            painted(cx).await;
            if let Ok(Some(at)) = cx.update(|_, cx| cx.global::<Bench>().report.marks.get(&mark).copied()) {
                out.push((key, at - start));
                break;
            }
        }
    }
    out
}

/// Filter the Issues queue by each query, time change -> first filtered page
/// painted, and return the p95. `None` when the queue never showed.
async fn search_p95(ws: &Entity<Workspace>, cx: &mut AsyncWindowContext) -> Option<f64> {
    let _ = cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open(ViewRef::Issues { repo_id: None }, window, cx)));
    painted(cx).await;
    let view = cx.update(|_, cx| cx.global::<Bench>().issues.clone()).ok()??;
    let mut samples = Vec::with_capacity((SEARCH_ROUNDS - 1) * SEARCH_QUERIES.len());
    for round in 0..SEARCH_ROUNDS {
        for query in SEARCH_QUERIES {
            let start = epoch_ms();
            let _ = cx.update(|window, cx| {
                cx.global_mut::<Bench>().report.marks.remove("filter_painted");
                crate::views::set_filter(&view, query, window, cx);
            });
            for _ in 0..OPEN_ITEM_MAX_FRAMES {
                painted(cx).await;
                let mark = cx.update(|_, cx| cx.global::<Bench>().report.marks.get("filter_painted").copied());
                if let Ok(Some(at)) = mark {
                    if round > 0 {
                        samples.push(at - start);
                    }
                    break;
                }
            }
        }
    }
    let _ = cx.update(|window, cx| crate::views::set_filter(&view, "", window, cx));
    painted(cx).await;
    if samples.is_empty() {
        return None;
    }
    samples.sort_by(f64::total_cmp);
    Some(samples[samples.len() * 95 / 100])
}

/// Open the fake PR with the most comments in a PR tab, then scroll its
/// Conversation tab down and back up for two seconds and count painted
/// frames. `None` when the data has no PR with comments.
async fn scroll_conversation(ws: &Entity<Workspace>, cx: &mut AsyncWindowContext) -> Option<f64> {
    let pr: i64 = cx
        .update(|_, cx| {
            crate::accounts::Accounts::active(cx).read(cx).db().read(|c| {
                c.query_row(
                    "SELECT c.issue_id FROM comments c JOIN issues i ON i.id = c.issue_id WHERE i.is_pr = 1 \
                     GROUP BY c.issue_id ORDER BY count(*) DESC, c.issue_id LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()
            })
        })
        .ok()?
        .ok()??;
    let _ = cx.update(|_, cx| cx.global_mut::<Bench>().conversation = None);
    let _ = cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open(ViewRef::Pr { id: pr }, window, cx)));
    let mut state = None;
    for _ in 0..CONVERSATION_LOAD_MAX_FRAMES {
        painted(cx).await;
        state = cx.update(|_, cx| cx.global::<Bench>().conversation.clone()).ok()?.filter(|s| s.item_count() > 0);
        if state.is_some() {
            break;
        }
    }
    Some(scroll_list("conversation", &state?, cx).await)
}

/// Scroll `state` 40 px a frame, down and back up, for two seconds; the
/// painted frames per second.
async fn scroll_list(key: &str, state: &ListState, cx: &mut AsyncWindowContext) -> f64 {
    // Let the bodies lay out (the list measures them as they show).
    for _ in 0..10 {
        painted(cx).await;
    }
    let mut frames = 0u32;
    let mut down = true;
    let start = epoch_ms();
    let (mut last, mut intervals) = (start, Vec::new());
    while epoch_ms() - start < CONVERSATION_SCROLL_MS {
        let top = -state.scroll_px_offset_for_scrollbar().y;
        let max = state.max_offset_for_scrollbar().y;
        if down && top >= max {
            down = false;
        } else if !down && top <= px(0.) {
            down = true;
        }
        let step = px(CONVERSATION_SCROLL_PX).min(if down { max - top } else { top });
        state.scroll_by(if down { step } else { -step });
        painted(cx).await;
        let now = epoch_ms();
        intervals.push(now - last);
        last = now;
        frames += 1;
    }
    record_frames(format!("{key}_scroll"), vec![intervals], cx);
    f64::from(frames) * 1000. / (epoch_ms() - start)
}

/// Open the big fake diff in a PR tab, then scroll it for two seconds and
/// count painted frames. `None` when the data has no such PR or no clone.
async fn scroll_big_diff(ws: &Entity<Workspace>, cx: &mut AsyncWindowContext) -> Option<f64> {
    let pr = cx
        .update(|_, cx| {
            crate::accounts::Accounts::active(cx).read(cx).db().read(|c| {
                c.query_row("SELECT issue_id FROM pr_details WHERE head_ref = ?1", [BIG_DIFF_HEAD_REF], |r| r.get(0)).optional()
            })
        })
        .ok()?
        .ok()??;
    let _ = cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open(ViewRef::Pr { id: pr }, window, cx)));
    let start = epoch_ms();
    loop {
        painted(cx).await;
        // The tab bar (and so the Files tab) shows once the details are read.
        let _ = cx.update(|window, cx| window.dispatch_action(Box::new(crate::views::ShowFiles), cx));
        let done = cx.update(|_, cx| cx.global::<Bench>().report.marks.contains_key("diff_painted")).ok()?;
        if done {
            break;
        }
        if epoch_ms() - start > DIFF_LOAD_MAX_MS {
            eprintln!("forkline bench: the {BIG_DIFF_HEAD_REF} diff did not load");
            return None;
        }
    }
    let scroll = cx
        .update(|window, cx| {
            let diff = cx.global::<Bench>().diff.clone()?;
            window.focus(&diff.focus_handle(cx), cx);
            cx.build_action("diff::ScrollDown", None).ok()
        })
        .ok()??;
    // Let syntax emphasis land before measuring.
    for _ in 0..10 {
        painted(cx).await;
    }
    let mut frames = 0u32;
    let start = epoch_ms();
    let (mut last, mut intervals) = (start, Vec::new());
    while epoch_ms() - start < DIFF_SCROLL_MS {
        let _ = cx.update(|window, cx| {
            for _ in 0..SCROLLS_PER_FRAME {
                window.dispatch_action(scroll.boxed_clone(), cx);
            }
        });
        painted(cx).await;
        let now = epoch_ms();
        intervals.push(now - last);
        last = now;
        frames += 1;
    }
    record_frames("diff_scroll".into(), vec![intervals], cx);
    Some(f64::from(frames) * 1000. / (epoch_ms() - start))
}
