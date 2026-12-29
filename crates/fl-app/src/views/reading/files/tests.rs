use std::path::Path;
use std::process::Command;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, ElementId, Entity, Focusable as _, SharedString, TestAppContext, px, size};

use super::{DiffFile, FilesTab, Load};
use crate::test_support::{cancel_change, click_now, press_now, write};
use crate::view_ref::ViewRef;
use crate::views::reading::tests::{SEED, active_pane, is_pr_detail, open_pr_in, panes, read_db, select, wait_for};
use crate::views::reading::{PaneTab, ReadingPane};
use crate::workspace::Workspace;

const PATHS: [&str; 3] = ["a.txt", "b.txt", "src/c.rs"];
/// Line 4 of `src/c.rs` in the head commit: a GitHub token (`ghp_` + 36).
const TOKEN_LINE: &str = "let token = \"ghp_x7Kq2mN9pR4tW8vY3zB6cD1fH5jL0sA2eG7i\";";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A base and a head commit that change three files, cloned bare to the path
/// the app reads offline (`<data>/git/o/b.git`). Returns (base, head).
fn make_clone(data: &Path) -> (String, String) {
    let work = data.join("work");
    std::fs::create_dir_all(work.join("src")).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    for p in PATHS {
        std::fs::write(work.join(p), "one\ntwo\nthree\n").unwrap();
    }
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "base"]);
    let base = git(&work, &["rev-parse", "HEAD"]);
    for p in PATHS {
        let last = if p == "src/c.rs" { TOKEN_LINE } else { "four" };
        std::fs::write(work.join(p), format!("one\nTWO\nthree\n{last}\n")).unwrap();
    }
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "head"]);
    let head = git(&work, &["rev-parse", "HEAD"]);
    let bare = data.join("git").join("o").join("b.git");
    std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
    git(data, &["clone", "-q", "--bare", work.to_str().unwrap(), bare.to_str().unwrap()]);
    (base, head)
}

fn start(cx: &mut TestAppContext, dir: &Path) -> (AnyWindowHandle, Entity<Workspace>) {
    let (base, head) = make_clone(dir);
    let sql = format!(
        "{SEED}
         UPDATE pr_details SET base_oid = '{base}', head_oid = '{head}', changed_files = 3 WHERE issue_id = 3;
         INSERT INTO review_threads(id,node_id,pr_id,path,side,line,is_resolved) VALUES (1,'T',3,'a.txt','RIGHT',2,0);
         INSERT INTO review_comments(id,thread_id,author_id,body_md,created_at) VALUES (1,1,2,'please check',1);"
    );
    crate::test_support::start(cx, dir, &sql)
}

fn ready(cx: &mut TestAppContext, tab: &Entity<FilesTab>) -> bool {
    cx.read(|cx| matches!(tab.read(cx).load, Load::Ready(())))
}

fn files_tab(cx: &mut TestAppContext, reading: &Entity<ReadingPane>) -> Entity<FilesTab> {
    cx.read(|cx| reading.read(cx).shown.files.clone().expect("files tab"))
}

/// Open PR 3 beside the Inbox and show its Files tab once loaded.
fn open_files(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>) -> (Entity<ReadingPane>, Entity<FilesTab>) {
    let (queue, reading) = panes(cx, handle, ws);
    select(cx, handle, &queue, "101");
    wait_for(cx, "PR detail", |cx| is_pr_detail(cx, &reading));
    reading.update(cx, |pane, cx| pane.set_tab(PaneTab::Files, cx));
    let tab = files_tab(cx, &reading);
    wait_for(cx, "files ready", |cx| ready(cx, &tab));
    (reading, tab)
}

/// How many `id` the next frame draws.
fn count(cx: &mut TestAppContext, handle: AnyWindowHandle, id: impl Into<ElementId>) -> usize {
    let id = id.into();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.find_all(id).len()
    })
    .unwrap()
}

fn current(cx: &mut TestAppContext, tab: &Entity<FilesTab>) -> Option<usize> {
    cx.read(|cx| tab.read(cx).current)
}

fn is_viewed(cx: &mut TestAppContext, tab: &Entity<FilesTab>, path: &str) -> bool {
    cx.read(|cx| tab.read(cx).viewed.contains(path))
}

fn is_collapsed(cx: &mut TestAppContext, tab: &Entity<FilesTab>, path: &str) -> bool {
    cx.read(|cx| tab.read(cx).diff.as_ref().unwrap().read(cx).is_file_collapsed(path))
}

fn viewed_rows(cx: &mut TestAppContext) -> Vec<String> {
    read_db(cx, |c| {
        c.prepare("SELECT path FROM pr_viewed_files WHERE pr_id = 3 ORDER BY path")?
            .query_map([], |r| r.get(0))?
            .collect()
    })
}

#[gpui_kit::test]
fn the_files_tab_loads_files_diff_and_threads(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    cx.read(|cx| {
        let tab = tab.read(cx);
        let paths: Vec<&str> = tab.files.iter().map(|f| f.path().as_ref()).collect();
        assert_eq!(paths, PATHS);
        assert_eq!(tab.current, Some(0));
        assert!(tab.diff.is_some());
        assert_eq!(tab.threads.len(), 1);
        assert_eq!(tab.threads[0].path, "a.txt");
        assert_eq!(tab.file_count(), Some(3));
    });
}

#[gpui_kit::test]
fn brackets_step_between_files_and_wrap(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    press_now(cx, handle, "]");
    assert_eq!(current(cx, &tab), Some(1));
    press_now(cx, handle, "[");
    assert_eq!(current(cx, &tab), Some(0));
    press_now(cx, handle, "[");
    assert_eq!(current(cx, &tab), Some(2));
    press_now(cx, handle, "]");
    assert_eq!(current(cx, &tab), Some(0));
}

#[gpui_kit::test]
fn v_marks_a_file_viewed_and_again_unmarks_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    press_now(cx, handle, "v");
    assert!(is_viewed(cx, &tab, "a.txt"));
    assert!(is_collapsed(cx, &tab, "a.txt"));
    assert!(!is_collapsed(cx, &tab, "b.txt"));
    assert_eq!(current(cx, &tab), Some(1));
    wait_for(cx, "viewed row", |cx| viewed_rows(cx) == ["a.txt"]);
    let head: String = read_db(cx, |c| c.query_row("SELECT head_oid FROM pr_viewed_files WHERE pr_id = 3", [], |r| r.get(0)));
    assert_eq!(head.len(), 40);

    // Back to a.txt, then `v` again.
    press_now(cx, handle, "[");
    assert_eq!(current(cx, &tab), Some(0));
    press_now(cx, handle, "v");
    assert!(!is_viewed(cx, &tab, "a.txt"));
    assert!(!is_collapsed(cx, &tab, "a.txt"));
    wait_for(cx, "viewed row gone", |cx| viewed_rows(cx).is_empty());
    // Unmarking stays on the file.
    assert_eq!(current(cx, &tab), Some(0));
}

#[gpui_kit::test]
fn viewing_every_file_stays_on_the_last_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    for _ in 0..3 {
        press_now(cx, handle, "v");
    }
    for p in PATHS {
        assert!(is_viewed(cx, &tab, p), "{p}");
        assert!(is_collapsed(cx, &tab, p), "{p}");
    }
    assert_eq!(current(cx, &tab), Some(2));
    wait_for(cx, "three rows", |cx| viewed_rows(cx).len() == 3);
}

#[gpui_kit::test]
fn viewed_files_persist_in_a_fresh_files_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    press_now(cx, handle, "v");
    wait_for(cx, "viewed row", |cx| viewed_rows(cx) == ["a.txt"]);
    drop(tab);

    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Pr { id: 3 }, window, cx));
    })
    .unwrap();
    let reading = active_pane(cx, handle, &ws);
    wait_for(cx, "PR detail", |cx| is_pr_detail(cx, &reading));
    reading.update(cx, |pane, cx| pane.set_tab(PaneTab::Files, cx));
    let fresh = files_tab(cx, &reading);
    wait_for(cx, "files ready", |cx| ready(cx, &fresh));
    assert!(is_viewed(cx, &fresh, "a.txt"));
    assert!(is_collapsed(cx, &fresh, "a.txt"));
    assert!(!is_viewed(cx, &fresh, "b.txt"));
    assert!(!is_collapsed(cx, &fresh, "b.txt"));
    assert_eq!(current(cx, &fresh), Some(1));
}

#[gpui_kit::test]
fn file_keys_do_nothing_outside_the_files_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = panes(cx, handle, &ws);
    select(cx, handle, &queue, "101");
    wait_for(cx, "PR detail", |cx| is_pr_detail(cx, &reading));
    press_now(cx, handle, "]");
    press_now(cx, handle, "[");
    press_now(cx, handle, "v");
    cx.run_until_parked();
    cx.read(|cx| assert!(reading.read(cx).shown.files.is_none()));
    assert!(viewed_rows(cx).is_empty());

    // After a visit to Files, the keys stay quiet on another tab.
    reading.update(cx, |pane, cx| pane.set_tab(PaneTab::Files, cx));
    let tab = files_tab(cx, &reading);
    wait_for(cx, "files ready", |cx| ready(cx, &tab));
    reading.update(cx, |pane, cx| pane.set_tab(PaneTab::Conversation, cx));
    press_now(cx, handle, "]");
    press_now(cx, handle, "v");
    cx.run_until_parked();
    assert_eq!(current(cx, &tab), Some(0));
    assert!(!is_viewed(cx, &tab, "a.txt"));
    assert!(viewed_rows(cx).is_empty());
}

// ---- threads (parity step 4) -----------------------------------------------

fn thread(cx: &mut TestAppContext, tab: &Entity<FilesTab>) -> (bool, usize) {
    cx.read(|cx| {
        let t = &tab.read(cx).threads[0];
        (t.is_resolved, t.comments.len())
    })
}

fn kinds(cx: &mut TestAppContext) -> Vec<(String, String)> {
    read_db(cx, |c| {
        c.prepare("SELECT kind, payload_json FROM action_queue ORDER BY id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    })
}

#[gpui_kit::test]
fn resolve_then_unresolve_a_thread(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    click_now(cx, handle, ("thread-resolve", 0usize));
    // Applied at once; the threads reload on `pr`.
    wait_for(cx, "resolved", |cx| thread(cx, &tab).0);
    let resolve: Vec<String> =
        kinds(cx).into_iter().filter(|(k, _)| k == "resolve_thread").map(|(_, p)| p).collect();
    assert!(resolve.last().is_some_and(|p| p.contains("true")), "{resolve:?}");
    // It folds to a row, which opens it again.
    assert_eq!(count(cx, handle, ("thread-resolve", 0usize)), 0);
    click_now(cx, handle, ("files-thread", 0usize));
    click_now(cx, handle, ("thread-resolve", 0usize));
    wait_for(cx, "open again", |cx| !thread(cx, &tab).0);
    let pending: i64 = read_db(cx, |c| {
        c.query_row("SELECT COUNT(*) FROM pending_fields WHERE table_name = 'review_threads'", [], |r| r.get(0))
    });
    assert_eq!(pending, 1, "the unresolve supersedes the resolve");
}

/// Add thread 2 with one comment, on `line` (SQL) of `path`.
fn add_thread(cx: &mut TestAppContext, tab: &Entity<FilesTab>, path: &str, line: &str) {
    let sql = format!(
        "INSERT INTO review_threads(id,node_id,pr_id,path,side,line,is_resolved,is_outdated) VALUES (2,'T2',3,'{path}','RIGHT',{line},0,{line} IS NULL);
         INSERT INTO review_comments(id,thread_id,author_id,body_md,created_at) VALUES (2,2,2,'old',1);"
    );
    write(cx, &sql, fl_types::Scope::PR);
    wait_for(cx, "second thread", |cx| cx.read(|cx| tab.read(cx).threads.len() == 2));
}

/// How often the thread at `ix` is on show as a card, and as a row.
fn drawn(cx: &mut TestAppContext, handle: AnyWindowHandle, ix: usize) -> (usize, usize) {
    (count(cx, handle, ("thread-resolve", ix)), count(cx, handle, ("files-thread", ix)))
}

#[gpui_kit::test]
fn an_open_thread_is_a_card_and_an_outdated_one_a_row_until_a_click(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    add_thread(cx, &tab, "b.txt", "NULL");
    assert_eq!(drawn(cx, handle, 0), (1, 0));
    assert_eq!(drawn(cx, handle, 1), (0, 1));
    click_now(cx, handle, ("files-thread", 1usize));
    assert_eq!(drawn(cx, handle, 1), (1, 1));
    click_now(cx, handle, ("files-thread", 1usize));
    assert_eq!(drawn(cx, handle, 1), (0, 1));
    // The comment count of the file opens it.
    click_now(cx, handle, ("files-comments", 1usize));
    assert_eq!(drawn(cx, handle, 1), (1, 1));
}

/// The patch does not have the line, or not even the file: the thread is
/// under the header of the file, or over the diff.
#[gpui_kit::test]
fn a_thread_without_a_place_in_the_patch_is_still_on_show(cx: &mut TestAppContext) {
    for path in ["b.txt", "gone.txt"] {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = start(cx, dir.path());
        let (_, tab) = open_files(cx, handle, &ws);
        add_thread(cx, &tab, path, "99");
        assert_eq!(drawn(cx, handle, 1), (0, 1), "{path}");
        click_now(cx, handle, ("files-thread", 1usize));
        assert_eq!(drawn(cx, handle, 1), (1, 1), "{path}");
        click_now(cx, handle, ("thread-reply", 1usize));
        cx.update_window(handle, |_, window, cx| window.input("ok", cx)).unwrap();
        press_now(cx, handle, "ctrl-enter");
        wait_for(cx, "reply shown", |cx| cx.read(|cx| tab.read(cx).threads[1].comments.len() == 2));
    }
}

#[test]
fn the_lines_on_show_are_those_of_the_hunks() {
    let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,2 +1,3 @@ fn x\n one\n+@@ -90 +90 @@\n two\n@@ -9 +10,2 @@\n-x\n+y\n+z\n\
                 diff --git a/n b/n\nnew file mode 100644\n--- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+one\n";
    let files = DiffFile::parse(patch).unwrap();
    let shown = super::shown_lines(patch, &files);
    assert_eq!(shown["a"], [vec![1..3, 9..10], vec![1..4, 10..12]]);
    assert_eq!(shown["n"].concat(), [0..0, 1..2]);
}

#[gpui_kit::test]
fn the_newest_thread_reload_wins(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    // The first reload reads the thread open; it is resolved before the second.
    tab.update(cx, |tab, cx| tab.reload_threads(cx));
    cx.read(|cx| {
        let db = tab.read(cx).store.read(cx).db().clone();
        db.write(|c| c.execute_batch("UPDATE review_threads SET is_resolved = 1")).unwrap();
    });
    tab.update(cx, |tab, cx| tab.reload_threads(cx));
    wait_for(cx, "resolved", |cx| thread(cx, &tab).0);
    cx.run_until_parked();
    assert!(thread(cx, &tab).0, "the older read does not overwrite the newer one");
}

#[gpui_kit::test]
fn reply_in_a_thread_with_ctrl_enter(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    click_now(cx, handle, ("thread-reply", 0usize));
    cx.read(|cx| assert!(tab.read(cx).reply.is_some()));
    // Keys type into the box: `v` and `]` do not act.
    cx.update_window(handle, |_, window, cx| window.input("fixed in v2]", cx)).unwrap();
    press_now(cx, handle, "ctrl-enter");
    cx.read(|cx| assert!(tab.read(cx).reply.is_none()));
    wait_for(cx, "reply shown", |cx| thread(cx, &tab).1 == 2);
    let reply = kinds(cx).into_iter().find(|(k, _)| k == "reply_thread").unwrap().1;
    assert!(reply.contains("fixed in v2]"), "payload: {reply}");
    assert_eq!(current(cx, &tab), Some(0));
    assert!(!is_viewed(cx, &tab, "a.txt"));
}

#[gpui_kit::test]
fn escape_cancels_a_thread_reply(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    click_now(cx, handle, ("thread-reply", 0usize));
    cx.update_window(handle, |_, window, cx| window.input("draft", cx)).unwrap();
    press_now(cx, handle, "escape");
    cx.read(|cx| assert!(tab.read(cx).reply.is_none()));
    cx.run_until_parked();
    assert!(kinds(cx).iter().all(|(k, _)| k != "reply_thread"));
}

fn reply_text(cx: &mut TestAppContext, handle: AnyWindowHandle, tab: &Entity<FilesTab>) -> Option<(i64, String)> {
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    cx.read(|cx| tab.read(cx).reply.as_ref().map(|(id, reply)| (*id, reply.read(cx).value().to_string())))
}

#[gpui_kit::test]
fn the_text_of_a_cancelled_reply_goes_back_to_its_thread(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    let reply = |cx: &mut TestAppContext, text: &str| {
        click_now(cx, handle, ("thread-reply", 0usize));
        cx.update_window(handle, |_, window, cx| window.input(text, cx)).unwrap();
        press_now(cx, handle, "ctrl-enter");
        wait_for(cx, "reply queued", |cx| kinds(cx).iter().any(|(k, _)| k == "reply_thread"));
    };
    reply(cx, "fixed");
    cancel_change(cx, handle);
    assert_eq!(reply_text(cx, handle, &tab), Some((1, "fixed".into())));
    wait_for(cx, "the reply is off the page", |cx| thread(cx, &tab).1 == 1);
    // The user closes it: it does not come back.
    click_now(cx, handle, "thread-reply-cancel");
    assert_eq!(reply_text(cx, handle, &tab), None);

    // Not over a newer text.
    reply(cx, "fixed");
    click_now(cx, handle, ("thread-reply", 0usize));
    cx.update_window(handle, |_, window, cx| window.input("newer", cx)).unwrap();
    cancel_change(cx, handle);
    assert_eq!(reply_text(cx, handle, &tab), Some((1, "newer".into())));
}

/// The box of another thread opens before the text is sent.
/// Another item, and back to the files of the pull request.
fn away_and_back(cx: &mut TestAppContext, handle: AnyWindowHandle, reading: &Entity<ReadingPane>) -> Entity<FilesTab> {
    click_now(cx, handle, "reading-mode-thread");
    click_now(cx, handle, ("queue-row", 1usize));
    wait_for(cx, "issue detail", |cx| cx.read(|cx| reading.read(cx).shown.files.is_none()));
    click_now(cx, handle, ("queue-row", 0usize));
    wait_for(cx, "PR detail", |cx| is_pr_detail(cx, reading));
    press_now(cx, handle, "d");
    let tab = files_tab(cx, reading);
    wait_for(cx, "files ready", |cx| ready(cx, &tab));
    tab
}

#[gpui_kit::test]
fn a_written_reply_waits_for_its_thread(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (reading, tab) = open_files(cx, handle, &ws);
    add_thread(cx, &tab, "b.txt", "2");
    let write_reply = |cx: &mut TestAppContext, ix: usize, text: &str| {
        click_now(cx, handle, ("thread-reply", ix));
        cx.update_window(handle, |_, window, cx| window.input(text, cx)).unwrap();
    };
    write_reply(cx, 0, "fixed");
    write_reply(cx, 1, "no");
    assert_eq!(reply_text(cx, handle, &tab), Some((2, "no".into())));
    // The user goes on at its end.
    write_reply(cx, 0, " in v2");
    assert_eq!(reply_text(cx, handle, &tab), Some((1, "fixed in v2".into())));

    let tab = away_and_back(cx, handle, &reading);
    assert_eq!(reply_text(cx, handle, &tab), Some((1, "fixed in v2".into())));
    // One box at a time: the next text shows when this one is closed.
    click_now(cx, handle, "thread-reply-cancel");
    assert_eq!(reply_text(cx, handle, &tab), Some((2, "no".into())));
    click_now(cx, handle, "thread-reply-cancel");
    assert_eq!(reply_text(cx, handle, &tab), None);
}

// ---- inline review comments (parity step 5) --------------------------------

use gpui_kit::component::diff::{DiffLineRange, DiffSide};

fn open_composer(cx: &mut TestAppContext, handle: AnyWindowHandle, tab: &Entity<FilesTab>, range: DiffLineRange) {
    cx.update_window(handle, |_, window, cx| {
        tab.update(cx, |tab, cx| tab.open_composer(range, window, cx));
        window.render_frame(cx);
    })
    .unwrap();
}

/// The open comment box: its file, its lines and its text.
fn comment_box(cx: &mut TestAppContext, handle: AnyWindowHandle, tab: &Entity<FilesTab>) -> Option<(DiffLineRange, String)> {
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    cx.read(|cx| tab.read(cx).composer.as_ref().map(|(lines, state)| (lines.clone(), state.read(cx).value().to_string())))
}

fn drafts(cx: &mut TestAppContext, tab: &Entity<FilesTab>) -> Vec<fl_types::DraftReviewComment> {
    cx.read(|cx| tab.read(cx).drafts(cx).to_vec())
}

#[test]
fn a_range_on_one_side_is_a_multi_line_draft() {
    let d = super::comments::draft_for(&DiffLineRange::new("a.txt", DiffSide::Modified, 4, 2), "x".into());
    assert_eq!((d.side, d.line, d.start_line), (fl_types::DiffSide::Right, 4, Some(2)));
    let one = super::comments::draft_for(&DiffLineRange::new("a.txt", DiffSide::Original, 3, 3), "x".into());
    assert_eq!((one.side, one.line, one.start_line), (fl_types::DiffSide::Left, 3, None));
    // Across sides: a comment on the last line.
    let cross = super::comments::draft_for(
        &DiffLineRange::new("a.txt", DiffSide::Original, 2, 3).with_end_side(DiffSide::Modified),
        "x".into(),
    );
    assert_eq!((cross.side, cross.line, cross.start_line), (fl_types::DiffSide::Right, 3, None));
}

#[gpui_kit::test]
fn drafts_go_with_the_next_review(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (reading, tab) = open_files(cx, handle, &ws);
    open_composer(cx, handle, &tab, DiffLineRange::new("b.txt", DiffSide::Modified, 2, 2));
    // Keys type into the box: `v` and `]` do not act.
    cx.update_window(handle, |_, window, cx| window.input("nit: v]", cx)).unwrap();
    press_now(cx, handle, "ctrl-enter");
    let d = drafts(cx, &tab);
    assert_eq!(d.len(), 1);
    assert_eq!((d[0].path.as_str(), d[0].line, d[0].body_md.as_str()), ("b.txt", 2, "nit: v]"));
    cx.read(|cx| assert!(tab.read(cx).composer.is_none()));
    assert!(!is_viewed(cx, &tab, "a.txt"));
    assert!(kinds(cx).iter().all(|(k, _)| k != "submit_review"), "a draft sends nothing");

    // `R`, then Ctrl+Enter with no text: a COMMENT review with the draft.
    press_now(cx, handle, "r");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find_all("review-drafts").len(), 1);
    })
    .unwrap();
    press_now(cx, handle, "ctrl-enter");
    wait_for(cx, "review queued", |cx| kinds(cx).iter().any(|(k, _)| k == "submit_review"));
    let review = kinds(cx).into_iter().find(|(k, _)| k == "submit_review").unwrap().1;
    assert!(review.contains("COMMENT") && review.contains("b.txt") && review.contains("nit: v]"), "payload: {review}");
    assert!(kinds(cx).iter().all(|(k, _)| k != "comment"));
    assert!(drafts(cx, &tab).is_empty());
    // Applied at once: the draft is a thread now.
    wait_for(cx, "new thread", |cx| cx.read(|cx| tab.read(cx).threads.iter().any(|t| t.path == "b.txt")));
    cx.read(|cx| assert!(reading.read(cx).shown.reply.is_none()));
}

/// A cancelled review: its text is in the reply field again, and its inline
/// comments are drafts.
#[gpui_kit::test]
fn a_cancelled_review_gives_its_text_and_drafts_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (reading, tab) = open_files(cx, handle, &ws);
    open_composer(cx, handle, &tab, DiffLineRange::new("b.txt", DiffSide::Modified, 2, 2));
    cx.update_window(handle, |_, window, cx| window.input("nit", cx)).unwrap();
    press_now(cx, handle, "ctrl-enter");
    press_now(cx, handle, "r");
    cx.update_window(handle, |_, window, cx| window.input("so so", cx)).unwrap();
    press_now(cx, handle, "ctrl-enter");
    wait_for(cx, "review queued", |cx| kinds(cx).iter().any(|(k, _)| k == "submit_review"));
    wait_for(cx, "the thread of the comment", |cx| cx.read(|cx| tab.read(cx).threads.len() == 2));
    cancel_change(cx, handle);
    wait_for(cx, "the thread is gone", |cx| cx.read(|cx| tab.read(cx).threads.len() == 1));
    let back: Vec<String> = drafts(cx, &tab).into_iter().map(|d| d.body_md).collect();
    assert_eq!(back, ["nit"]);
    cx.read(|cx| assert_eq!(reading.read(cx).shown.reply.as_ref().unwrap().read(cx).value().as_ref(), "so so"));
}

#[gpui_kit::test]
fn approve_takes_the_drafts_too(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    open_composer(cx, handle, &tab, DiffLineRange::new("a.txt", DiffSide::Modified, 2, 4));
    cx.update_window(handle, |_, window, cx| window.input("these lines", cx)).unwrap();
    press_now(cx, handle, "ctrl-enter");
    press_now(cx, handle, "a");
    assert!(drafts(cx, &tab).is_empty());
    // Undo puts them back; the next approve takes them again.
    click_now(cx, handle, "action-approve-undo");
    assert_eq!(drafts(cx, &tab).len(), 1);
    press_now(cx, handle, "a");
    cx.executor().advance_clock(crate::views::queue::UNDO_DONE);
    wait_for(cx, "review queued", |cx| kinds(cx).iter().any(|(k, _)| k == "submit_review"));
    let review = kinds(cx).into_iter().find(|(k, _)| k == "submit_review").unwrap().1;
    assert!(review.contains("APPROVE") && review.contains("\"start_line\":2"), "payload: {review}");
    assert!(drafts(cx, &tab).is_empty());
}

#[gpui_kit::test]
fn escape_cancels_the_box_and_remove_drops_a_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    open_composer(cx, handle, &tab, DiffLineRange::new("a.txt", DiffSide::Modified, 2, 2));
    cx.update_window(handle, |_, window, cx| window.input("gone", cx)).unwrap();
    press_now(cx, handle, "escape");
    cx.read(|cx| assert!(tab.read(cx).composer.is_none()));
    assert!(drafts(cx, &tab).is_empty());

    open_composer(cx, handle, &tab, DiffLineRange::new("a.txt", DiffSide::Modified, 2, 2));
    cx.update_window(handle, |_, window, cx| window.input("kept", cx)).unwrap();
    press_now(cx, handle, "ctrl-enter");
    assert_eq!(drafts(cx, &tab).len(), 1);
    tab.update(cx, |tab, cx| tab.remove_draft(0, cx));
    assert!(drafts(cx, &tab).is_empty());
}

/// It is not a draft before "Add to review".
#[gpui_kit::test]
fn a_written_comment_waits_for_its_pr(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (reading, tab) = open_files(cx, handle, &ws);
    let two = DiffLineRange::new("b.txt", DiffSide::Modified, 2, 3);
    open_composer(cx, handle, &tab, two.clone());
    cx.update_window(handle, |_, window, cx| window.input("why", cx)).unwrap();
    let tab = away_and_back(cx, handle, &reading);
    assert_eq!(comment_box(cx, handle, &tab), Some((two, "why".into())));
    assert!(drafts(cx, &tab).is_empty());

    // Moved to another line, it waits there.
    let one = DiffLineRange::new("a.txt", DiffSide::Original, 2, 2);
    open_composer(cx, handle, &tab, one.clone());
    let tab = away_and_back(cx, handle, &reading);
    assert_eq!(comment_box(cx, handle, &tab), Some((one.clone(), "why".into())));

    // The user goes on at its end, and adds it.
    open_composer(cx, handle, &tab, one);
    cx.update_window(handle, |_, window, cx| window.input(" two", cx)).unwrap();
    press_now(cx, handle, "ctrl-enter");
    let tab = away_and_back(cx, handle, &reading);
    assert_eq!(comment_box(cx, handle, &tab), None);
    let added = drafts(cx, &tab);
    assert_eq!(added.len(), 1);
    assert_eq!((added[0].path.as_str(), added[0].line, added[0].body_md.as_str()), ("a.txt", 2, "why two"));
}

#[gpui_kit::test]
fn two_views_of_a_pr_have_one_comment_box(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, beside) = open_files(cx, handle, &ws);
    let back = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| ws.update(cx, |ws, cx| ws.go_back(window, cx))).unwrap();
        comment_box(cx, handle, &beside)
    };
    let two = DiffLineRange::new("b.txt", DiffSide::Modified, 2, 3);
    open_composer(cx, handle, &beside, two.clone());
    cx.update_window(handle, |_, window, cx| window.input("why", cx)).unwrap();

    let reading = open_pr_in(cx, handle, &ws, 3);
    reading.update(cx, |pane, cx| pane.set_tab(PaneTab::Files, cx));
    let own = files_tab(cx, &reading);
    wait_for(cx, "files ready", |cx| ready(cx, &own));
    assert_eq!(comment_box(cx, handle, &own), Some((two, "why".into())));
    let one = DiffLineRange::new("a.txt", DiffSide::Modified, 2, 2);
    open_composer(cx, handle, &own, one.clone());
    cx.update_window(handle, |_, window, cx| window.input(" two", cx)).unwrap();
    assert_eq!(back(cx), Some((one.clone(), "why two".into())));

    open_pr_in(cx, handle, &ws, 3);
    open_composer(cx, handle, &own, one);
    press_now(cx, handle, "ctrl-enter");
    assert_eq!(back(cx), None, "it is a draft");
    assert_eq!(drafts(cx, &beside).len(), 1);
}

#[gpui_kit::test]
fn the_comment_button_opens_the_box_for_the_selected_lines(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    // Nothing selected: no button.
    assert_eq!(count(cx, handle, "files-comment"), 0);
    let diff = cx.read(|cx| tab.read(cx).diff.clone().unwrap());
    diff.update(cx, |diff, cx| {
        diff.set_selected_lines(Some(DiffLineRange::new("a.txt", DiffSide::Modified, 2, 3)), cx);
    });
    click_now(cx, handle, "files-comment");
    cx.update_window(handle, |_, window, cx| window.input("two lines", cx)).unwrap();
    press_now(cx, handle, "ctrl-enter");
    let d = drafts(cx, &tab);
    assert_eq!((d[0].path.as_str(), d[0].line, d[0].start_line), ("a.txt", 3, Some(2)));
}

// ---- drafts kept per PR for the session (parity G1 part 2) ------------------

fn add_draft(cx: &mut TestAppContext, handle: AnyWindowHandle, tab: &Entity<FilesTab>, text: &str) {
    open_composer(cx, handle, tab, DiffLineRange::new("b.txt", DiffSide::Modified, 2, 2));
    cx.update_window(handle, |_, window, cx| window.input(text, cx)).unwrap();
    press_now(cx, handle, "ctrl-enter");
}

fn store_count(cx: &mut TestAppContext, pr: i64) -> usize {
    cx.read(|cx| crate::accounts::Accounts::active(cx).read(cx).drafts().clone().read(cx).count(pr))
}

#[gpui_kit::test]
fn drafts_stay_with_the_pr_across_an_item_switch(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (reading, tab) = open_files(cx, handle, &ws);
    add_draft(cx, handle, &tab, "keep me");
    let (queue, _) = panes(cx, handle, &ws);
    // The PR's row (Inbox row 0, `101`) carries the mark; the next does not.
    // The rows are on show beside the thread.
    press_now(cx, handle, "d");
    let marks = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find_all(("queue-drafts", 1usize)).is_empty());
            window.find_all(("queue-drafts", 0usize)).len()
        })
        .unwrap()
    };
    assert_eq!(marks(cx), 1);

    // Another item: no dialog, the drafts stay in the store.
    select(cx, handle, &queue, "102");
    wait_for(cx, "issue detail", |cx| cx.read(|cx| reading.read(cx).shown.files.is_none()));
    assert_eq!(store_count(cx, 3), 1);
    assert_eq!(marks(cx), 1);

    // Back on the PR: the rebuilt Files tab shows the draft and the
    // composer still sends it.
    press_now(cx, handle, "k");
    assert_eq!(cx.read(|cx| queue.read(cx).selected_key().map(str::to_owned)).as_deref(), Some("101"));
    wait_for(cx, "PR detail", |cx| is_pr_detail(cx, &reading));
    reading.update(cx, |pane, cx| pane.set_tab(PaneTab::Files, cx));
    let tab = files_tab(cx, &reading);
    wait_for(cx, "files ready", |cx| ready(cx, &tab));
    assert_eq!(drafts(cx, &tab)[0].body_md, "keep me");
    press_now(cx, handle, "a");
    cx.executor().advance_clock(crate::views::queue::UNDO_DONE);
    wait_for(cx, "review queued", |cx| kinds(cx).iter().any(|(k, _)| k == "submit_review"));
    assert!(kinds(cx).into_iter().any(|(k, p)| k == "submit_review" && p.contains("keep me")));
    assert_eq!(store_count(cx, 3), 0);
    assert_eq!(marks(cx), 0);
}

#[gpui_kit::test]
fn quit_with_drafts_asks_first(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    add_draft(cx, handle, &tab, "unsent");
    let mut window = gpui_kit::VisualTestContext::from_window(handle, cx);

    assert!(!window.simulate_close());
    assert!(window.has_pending_prompt());
    window.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);

    assert!(!window.simulate_close());
    window.simulate_prompt_answer("Quit");
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.windows().is_empty()));
}

/// With the icon in the system tray, closing the window keeps the drafts.
/// "Quit" in the tray asks.
#[gpui_kit::test]
fn a_window_in_the_tray_closes_without_a_question(cx: &mut TestAppContext) {
    use crate::workspace::{InTray, may_quit};

    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    add_draft(cx, handle, &tab, "unsent");
    cx.update(|cx| cx.set_global(InTray));
    let mut window = gpui_kit::VisualTestContext::from_window(handle, cx);

    assert!(!window.simulate_close());
    assert!(!window.has_pending_prompt());
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);

    // A second "Quit" does not ask a second time.
    for _ in 0..2 {
        assert!(!cx.update_window(handle, |_, window, cx| may_quit(window, cx)).unwrap());
        cx.run_until_parked();
    }
    window.simulate_prompt_answer("Quit");
    assert!(!window.has_pending_prompt());
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.windows().is_empty()));
}

#[gpui_kit::test]
fn quit_with_a_written_comment_asks_first(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    open_composer(cx, handle, &tab, DiffLineRange::new("b.txt", DiffSide::Modified, 2, 2));
    cx.update_window(handle, |_, window, cx| window.input("why", cx)).unwrap();
    let mut window = gpui_kit::VisualTestContext::from_window(handle, cx);
    assert!(!window.simulate_close());
    window.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    // The user drops it.
    press_now(cx, handle, "escape");
    assert!(window.simulate_close());
}

/// "Hide secrets in code" changes only the font: the diff draws the line in
/// Obel Mono Masked, and copying it gives the full token.
#[gpui_kit::test]
fn copying_a_masked_line_gives_the_full_token(cx: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::component::diff::{DiffLineRange, DiffSide};

    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    assert!(cx.read(|cx| cx.try_global::<crate::fonts::Fonts>().copied().unwrap_or_default().mask_secrets));
    assert_eq!(cx.read(|cx| cx.theme().mono_font_family.clone()), "Obel Mono Masked");
    let diff = cx.read(|cx| tab.read(cx).diff.clone().unwrap());
    diff.update(cx, |diff, cx| {
        diff.set_selected_lines(Some(DiffLineRange::new(gpui_kit::SharedString::from("src/c.rs"), DiffSide::Modified, 4, 4)), cx)
    });
    let copied = cx.read(|cx| diff.read(cx).selected_text(cx));
    assert_eq!(copied.trim_end(), TOKEN_LINE);
}

/// With each bundled font (real DirectWrite metrics), queue rows, tab titles
/// and diff lines keep their fixed heights; at another font size, queue rows
/// and diff lines scale with it.
#[test]
fn rows_tabs_and_diff_lines_keep_their_heights_with_every_font() {
    use crate::fonts::{CODE_FONTS, Fonts, UI_FONTS};
    use crate::theme::{LINE_CODE, ROW_HEIGHT};

    crate::test_support::with_real_text("rows_tabs_and_diff_lines_keep_their_heights_with_every_font", |cx| {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = start(cx, dir.path());
        let (reading, _) = open_files(cx, handle, &ws);
        let mut tab_height = std::collections::HashMap::new();
        // Every interface font, every code font, and Obel Mono unmasked.
        let mut choices: Vec<Fonts> = UI_FONTS.iter().map(|ui| Fonts { ui, ..Fonts::default() }).collect();
        choices.extend(CODE_FONTS.iter().map(|mono| Fonts { mono, ..Fonts::default() }));
        choices.push(Fonts { mask_secrets: false, ..Fonts::default() });
        for size in [crate::fonts::SIZES[0], 140] {
            choices.push(Fonts { size, ..Fonts::default() });
        }
        for fonts in choices {
            let label = format!("{} + {} at {}%", fonts.ui.title, fonts.code().title, fonts.size);
            let scale = f32::from(fonts.size) / 100.;
            // Layout snaps to whole pixels, so a scaled height may be off by
            // a fraction.
            let slack = gpui_kit::px(if fonts.size == 100 { 0.01 } else { 1. });
            cx.update(|cx| {
                cx.set_global(fonts);
                crate::fonts::apply(cx);
            });
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                // The rows are beside the thread, the lines are in the diff.
                reading.update(cx, |pane, cx| pane.set_tab(PaneTab::Conversation, cx));
                window.render_frame(cx);
                let rows = window.find_all(("queue-row", 0usize));
                assert!(!rows.is_empty(), "{label}: a queue row");
                for row in rows {
                    let h = row.bounds().size.height;
                    assert!((h - gpui_kit::px(ROW_HEIGHT * scale)).abs() < slack, "{label}: queue row {h:?}");
                }
                let toggles = window.find_all("reading-mode-toggle");
                assert!(!toggles.is_empty(), "{label}: mode toggle");
                for t in toggles {
                    let h = t.bounds().size.height;
                    assert_eq!(*tab_height.entry(fonts.size).or_insert(h), h, "{label}: mode toggle");
                }
                reading.update(cx, |pane, cx| pane.set_tab(PaneTab::Files, cx));
                window.render_frame(cx);
                let lines = window.find_all(("line", 0usize));
                assert!(!lines.is_empty(), "{label}: a diff line");
                for line in lines {
                    let h = line.bounds().size.height;
                    assert!((h - LINE_CODE * scale).abs() < slack, "{label}: diff line {h:?}");
                }
            })
            .unwrap();
        }
    });
}

/// A review the queue rejects goes back to the drafts of the account it was
/// written in, also after a switch to another account closed its pane.
#[gpui_kit::test]
fn a_rejected_review_keeps_its_drafts_after_a_switch(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (reading, tab) = open_files(cx, handle, &ws);
    add_draft(cx, handle, &tab, "nit");
    let pr = cx.read(|cx| tab.read(cx).pr_id);
    let first = cx.read(crate::accounts::Accounts::active);
    let second = cx.update(|cx| {
        // Too long: the queue refuses it, on another thread.
        let body = "x".repeat(70_000);
        reading.update(cx, |pane, cx| pane.submit_review(pr, fl_types::ReviewEvent::Comment, body, cx));
        assert_eq!(first.read(cx).drafts().read(cx).count(pr), 0, "the review took the draft");
        let second = crate::accounts::Accounts::open(other.path(), cx);
        crate::accounts::Accounts::set_active(second.clone(), cx);
        second
    });
    // Nothing else holds the pane: it is gone before the queue answers.
    drop((ws, reading, tab));
    cx.update_window(handle, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();
    wait_for(cx, "the draft is back", |cx| cx.read(|cx| first.read(cx).drafts().read(cx).count(pr) == 1));
    assert_eq!(cx.read(|cx| second.read(cx).drafts().read(cx).count(pr)), 0);
}

/// A Viewed change the database refuses goes back, and says so.
#[gpui_kit::test]
fn a_failed_viewed_change_goes_back_and_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    crate::test_support::drop_table(cx, "pr_viewed_files");
    press_now(cx, handle, "v");
    cx.run_until_parked();
    assert!(!is_viewed(cx, &tab, "a.txt"));
    assert!(!is_collapsed(cx, &tab, "a.txt"));
    let text = cx.read(|cx| tab.read(cx).notice.clone().unwrap_or_default());
    assert!(text.starts_with("Cannot save Viewed: "), "{text}");
}

// ---- the file list in the place of the queue --------------------------------

/// `D`, Esc and the button above the files bring the queue back, with its
/// selection and the focus.
#[gpui_kit::test]
fn the_file_list_takes_the_place_of_the_queue_and_gives_it_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (reading, tab) = open_files(cx, handle, &ws);
    let (queue, _) = panes(cx, handle, &ws);
    let state = |cx: &mut TestAppContext| {
        let files = count(cx, handle, ("files-row", 0usize));
        let rows = count(cx, handle, ("queue-row", 0usize));
        let focused = cx.update_window(handle, |_, window, cx| queue.read(cx).focus.is_focused(window)).unwrap();
        (files, rows, focused)
    };
    assert_eq!(state(cx), (1, 0, true));
    press_now(cx, handle, "d");
    assert_eq!(state(cx), (0, 1, true));
    press_now(cx, handle, "d");
    // j and k step through the files, not through the hidden queue.
    press_now(cx, handle, "j");
    assert_eq!(current(cx, &tab), Some(1));
    press_now(cx, handle, "k");
    assert_eq!(current(cx, &tab), Some(0));
    assert_eq!(cx.read(|cx| queue.read(cx).selected_key().map(str::to_owned)).as_deref(), Some("101"));
    press_now(cx, handle, "escape");
    assert_eq!(state(cx), (0, 1, true));
    press_now(cx, handle, "d");
    click_now(cx, handle, "files-back");
    assert_eq!(state(cx), (0, 1, true));
    assert!(cx.read(|cx| reading.read(cx).shown.tab == PaneTab::Conversation));
    assert_eq!(cx.read(|cx| queue.read(cx).selected_key().map(str::to_owned)).as_deref(), Some("101"));
}

/// `/` from a diff: the queue comes back and its filter takes the text.
#[gpui_kit::test]
fn slash_in_a_diff_goes_to_the_filter_of_the_queue(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    open_files(cx, handle, &ws);
    press_now(cx, handle, "/");
    assert_eq!(count(cx, handle, ("queue-row", 0usize)), 1);
    let (queue, _) = panes(cx, handle, &ws);
    cx.update_window(handle, |_, window, cx| assert!(!queue.read(cx).focus.is_focused(window) && queue.read(cx).focus.contains_focused(window, cx)))
        .unwrap();
}

/// A click on a file goes to it; the count beside it goes to its first open
/// comment, on the lines it is about.
#[gpui_kit::test]
fn rows_go_to_the_file_and_to_its_comments(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    click_now(cx, handle, ("files-row", 2usize));
    assert_eq!(current(cx, &tab), Some(2));
    assert_eq!(count(cx, handle, ("files-comments", 1usize)), 0);
    click_now(cx, handle, ("files-comments", 0usize));
    assert_eq!(current(cx, &tab), Some(0));
    let selected = cx.read(|cx| tab.read(cx).diff.as_ref().unwrap().read(cx).selected_lines()).unwrap();
    assert_eq!((selected.path().as_ref(), selected.start(), selected.end()), ("a.txt", 2, 2));
    write(cx, "UPDATE review_threads SET is_resolved = 1", fl_types::Scope::PR);
    wait_for(cx, "resolved", |cx| thread(cx, &tab).0);
    assert_eq!(count(cx, handle, ("files-comments", 0usize)), 0);
}

/// Under 1000 px a button opens the files over the diff. Esc closes them
/// first, then the diff; a click on a file closes them too.
#[gpui_kit::test]
fn a_narrow_window_opens_the_files_over_the_diff(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (reading, tab) = open_files(cx, handle, &ws);
    assert_eq!(count(cx, handle, "files-list-open"), 0);
    cx.simulate_window_resize(handle, size(px(900.), px(700.)));
    assert_eq!(count(cx, handle, ("files-row", 0usize)), 0);
    click_now(cx, handle, "files-list-open");
    assert_eq!(count(cx, handle, "files-over"), 1);
    click_now(cx, handle, ("files-row", 1usize));
    assert_eq!((current(cx, &tab), count(cx, handle, "files-over")), (Some(1), 0));
    click_now(cx, handle, "files-list-open");
    press_now(cx, handle, "escape");
    assert_eq!(count(cx, handle, "files-over"), 0);
    assert!(cx.read(|cx| reading.read(cx).shown.tab == PaneTab::Files));
    press_now(cx, handle, "escape");
    assert!(cx.read(|cx| reading.read(cx).shown.tab == PaneTab::Conversation));
    assert_eq!(count(cx, handle, ("queue-row", 0usize)), 1);
}

/// The queue's filter field goes with the queue when a click opens the diff.
#[gpui_kit::test]
fn a_click_on_diff_takes_the_keys_from_the_filter_field(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = panes(cx, handle, &ws);
    select(cx, handle, &queue, "101");
    wait_for(cx, "PR detail", |cx| is_pr_detail(cx, &reading));
    press_now(cx, handle, "/");
    click_now(cx, handle, "reading-mode-diff");
    let tab = files_tab(cx, &reading);
    wait_for(cx, "files ready", |cx| ready(cx, &tab));
    press_now(cx, handle, "j");
    assert_eq!(current(cx, &tab), Some(1));
}

/// A button of the file list has the focus; Esc takes the list away.
#[gpui_kit::test]
fn escape_from_a_button_of_the_file_list_gives_the_keys_to_the_queue(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (reading, tab) = open_files(cx, handle, &ws);
    let (queue, _) = panes(cx, handle, &ws);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        queue.read(cx).focus.clone().focus(window, cx);
        window.focus_next(cx);
    })
    .unwrap();
    press_now(cx, handle, "escape");
    assert!(cx.read(|cx| reading.read(cx).shown.tab == PaneTab::Conversation));
    press_now(cx, handle, "d");
    assert!(cx.read(|cx| reading.read(cx).shown.tab == PaneTab::Files), "the keys still work");
    press_now(cx, handle, "j");
    assert_eq!(current(cx, &tab), Some(1));
}

/// A reply is open under the diff, but the focus is in the diff.
#[gpui_kit::test]
fn an_open_reply_does_not_leave_the_focus_in_a_closed_diff(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (reading, tab) = open_files(cx, handle, &ws);
    cx.update_window(handle, |_, window, cx| reading.read(cx).focus.clone().focus(window, cx)).unwrap();
    press_now(cx, handle, "r");
    assert!(cx.read(|cx| reading.read(cx).has_reply()));
    cx.update_window(handle, |_, window, cx| {
        let diff = tab.read(cx).diff.clone().unwrap();
        diff.focus_handle(cx).focus(window, cx);
        window.render_frame(cx);
    })
    .unwrap();
    press_now(cx, handle, "d");
    assert!(cx.read(|cx| reading.read(cx).shown.tab == PaneTab::Conversation));
    press_now(cx, handle, "d");
    assert!(cx.read(|cx| reading.read(cx).shown.tab == PaneTab::Files), "the keys still work");
}

/// Its first open comment has no line: the count goes to the file.
#[gpui_kit::test]
fn the_comment_count_goes_to_the_file_of_an_outdated_comment(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    add_thread(cx, &tab, "b.txt", "NULL");
    click_now(cx, handle, ("files-comments", 1usize));
    assert_eq!(current(cx, &tab), Some(1));
}

/// The list over the diff does not outlive the place it was opened in.
#[gpui_kit::test]
fn the_list_over_the_diff_closes_with_what_it_was_opened_for(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (reading, _) = open_files(cx, handle, &ws);
    let narrow = size(px(900.), px(700.));
    let on_diff = |cx: &mut TestAppContext| cx.read(|cx| reading.read(cx).shown.tab == PaneTab::Files);
    cx.simulate_window_resize(handle, narrow);
    // A comment was picked.
    click_now(cx, handle, "files-list-open");
    click_now(cx, handle, ("files-comments", 0usize));
    assert_eq!(count(cx, handle, "files-over"), 0);
    // The diff was left.
    click_now(cx, handle, "files-list-open");
    press_now(cx, handle, "d");
    press_now(cx, handle, "d");
    assert!(on_diff(cx));
    assert_eq!(count(cx, handle, "files-over"), 0);
    // The window grew: the list is beside the diff, and Esc leaves the diff.
    click_now(cx, handle, "files-list-open");
    cx.simulate_window_resize(handle, size(px(1200.), px(700.)));
    press_now(cx, handle, "escape");
    assert!(!on_diff(cx));
}

/// The kit's rows are as wide as the longest line of the diff; the Viewed
/// buttons stay in the window.
#[gpui_kit::test]
fn long_lines_do_not_push_the_viewed_buttons_out_of_sight(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    open_files(cx, handle, &ws);
    cx.simulate_window_resize(handle, size(px(600.), px(700.)));
    cx.run_until_parked();
    let rights = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            PATHS.map(|path| window.find(ElementId::from(SharedString::from(format!("files-viewed-{path}")))).bounds().right())
        })
        .unwrap();
    assert!(rights.iter().all(|right| *right < px(600.)), "{rights:?}");
}

/// An item's own tab has the files beside its diff. Esc goes to the thread;
/// a second Esc leaves the item.
#[gpui_kit::test]
fn an_items_own_tab_has_the_files_beside_the_diff(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Pr { id: 3 }, window, cx));
    })
    .unwrap();
    let reading = active_pane(cx, handle, &ws);
    wait_for(cx, "PR detail", |cx| is_pr_detail(cx, &reading));
    press_now(cx, handle, "d");
    let tab = files_tab(cx, &reading);
    wait_for(cx, "files ready", |cx| ready(cx, &tab));
    assert_eq!(count(cx, handle, ("files-row", 0usize)), 1);
    press_now(cx, handle, "j");
    assert_eq!(current(cx, &tab), Some(1));
    press_now(cx, handle, "escape");
    assert!(cx.read(|cx| reading.read(cx).shown.tab == PaneTab::Conversation));
    assert_eq!(count(cx, handle, ("files-row", 0usize)), 0);
    press_now(cx, handle, "escape");
    cx.run_until_parked();
    assert_eq!(count(cx, handle, ("queue-row", 0usize)), 1, "back in the Inbox");
}

/// Leaving the diff from a box in it: the keys still work.
#[gpui_kit::test]
fn the_focus_does_not_stay_in_a_closed_diff(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (reading, tab) = open_files(cx, handle, &ws);
    open_composer(cx, handle, &tab, DiffLineRange::new("b.txt", DiffSide::Modified, 2, 2));
    click_now(cx, handle, "reading-mode-thread");
    press_now(cx, handle, "d");
    assert!(cx.read(|cx| reading.read(cx).shown.tab == PaneTab::Files));
}
