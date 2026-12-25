//! What the account block and the activity tray say: the state of sync in one
//! phrase, and each task in words. Nothing is drawn here.

use std::time::Instant;

use fl_types::{Action, ActionId, IssueState, ReviewEvent, SyncError, SyncSource, SyncStatus, Task, TaskOf, TaskState, Timestamp};
use gpui_kit::SharedString;

use crate::accounts::Removal;
use crate::sync_text;
use crate::text::clock;
use crate::undo::Undo;

/// The state of sync. The most important one that applies, in this order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    SignedOut,
    /// So many changes GitHub refused.
    Refused(u32),
    /// Sync does not run at all.
    Stopped,
    /// So many sources failed, and what they are: "1 repository".
    Failed(u32, String),
    /// Another account needs the user, or so many of them.
    Account(String),
    Accounts(usize),
    Paused(Timestamp),
    /// So many changes wait for the connection.
    Offline(u32),
    /// So many changes are on the way.
    Sending(u32),
    /// Pinned repositories that had their first sync, and all of them.
    First(u32, u32),
    /// What the user asked for still syncs.
    Busy(String),
    Loading,
    Never,
    Current,
}

/// How much a [`State`] needs the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Quiet,
    /// The saved data is on show.
    Off,
    /// It goes on by itself.
    Warn,
    /// Only the user can help.
    Bad,
}

/// What the user waits for.
#[derive(Default)]
pub struct Work<'a> {
    pub tasks: &'a [Task],
    /// So many changes are not in the action queue yet.
    pub undo: u32,
    /// So many accounts are being removed.
    pub removing: usize,
}

impl State {
    /// `status`: `None` until it is read. `others`: the logins of the other
    /// accounts that need the user.
    pub fn new(status: Option<&SyncStatus>, signed_out: bool, others: &[&str], work: &Work) -> Self {
        let Some(s) = status else {
            return if signed_out { Self::SignedOut } else { Self::Loading };
        };
        // Explore is optional: only its own row says that it failed.
        let failed: Vec<&SyncSource> =
            s.sources.iter().filter(|s| s.error.is_some() && s.source != SyncSource::Explore).map(|s| &s.source).collect();
        let sources_asked =
            work.tasks.iter().filter(|t| matches!((&t.what, &t.state), (TaskOf::Source(_), TaskState::Waits | TaskState::Runs)));
        let asked: Vec<String> =
            sources_asked.map(|t| title(t, true)).chain((0..work.removing).map(|_| REMOVING.to_owned())).collect();
        let changes = s.pending_actions + work.undo;
        match (&s.problem, failed.as_slice(), others) {
            _ if signed_out || s.error.is_some() => Self::SignedOut,
            _ if s.failed_actions > 0 => Self::Refused(s.failed_actions),
            (Some(SyncError::NoAccess | SyncError::NotFound | SyncError::Other(_)), ..) => Self::Stopped,
            (_, [_, ..], _) => Self::Failed(failed.len() as u32, sources(&failed)),
            (.., [one]) => Self::Account((*one).to_owned()),
            (.., [_, ..]) => Self::Accounts(others.len()),
            (Some(SyncError::Limit { until }), ..) => Self::Paused(*until),
            (Some(SyncError::Offline), ..) => Self::Offline(changes),
            _ if changes > 0 => Self::Sending(changes),
            _ if s.repos_synced < s.repos_pinned => Self::First(s.repos_synced, s.repos_pinned),
            _ if asked.len() == 1 => Self::Busy(asked[0].clone()),
            _ if !asked.is_empty() => Self::Busy(format!("{} tasks left", asked.len())),
            _ if s.last_synced_at.is_none() => Self::Never,
            _ => Self::Current,
        }
    }

    /// Under the name: about 18 characters fit.
    pub fn line(&self) -> String {
        match self {
            Self::Refused(n) => format!("{n} not saved"),
            Self::Failed(n, _) => format!("{n} not synced"),
            Self::Offline(0) => "Offline".into(),
            Self::Offline(n) => format!("Offline, {n} waiting"),
            _ => self.sentence(),
        }
    }

    /// At the top of the opened tray.
    pub fn sentence(&self) -> String {
        match self {
            Self::SignedOut => "Sign in to sync".into(),
            Self::Refused(1) => "1 change was not saved".into(),
            Self::Refused(n) => format!("{n} changes were not saved"),
            Self::Stopped => "Sync stopped".into(),
            Self::Failed(_, what) => format!("{what} did not sync"),
            Self::Account(login) => format!("{login} needs you"),
            Self::Accounts(n) => format!("{n} accounts need you"),
            Self::Paused(until) => format!("Paused until {}", clock(*until)),
            Self::Offline(0) => "Offline. Showing saved data".into(),
            Self::Offline(1) => "Offline. 1 change waits".into(),
            Self::Offline(n) => format!("Offline. {n} changes wait"),
            Self::Sending(1) => "Sending 1 change".into(),
            Self::Sending(n) => format!("Sending {n} changes"),
            Self::First(done, all) => format!("Syncing {done} of {all}"),
            Self::Busy(what) => what.clone(),
            Self::Loading => "Loading…".into(),
            Self::Never => "Not synced yet".into(),
            Self::Current => "Up to date".into(),
        }
    }

    pub fn tone(&self) -> Tone {
        match self {
            Self::SignedOut | Self::Refused(_) => Tone::Bad,
            Self::Stopped | Self::Failed(..) | Self::Account(_) | Self::Accounts(_) | Self::Paused(_) => Tone::Warn,
            Self::Offline(_) => Tone::Off,
            Self::Sending(_) | Self::First(..) | Self::Busy(_) | Self::Loading | Self::Never | Self::Current => Tone::Quiet,
        }
    }

    pub fn ring(&self) -> Ring {
        match self {
            Self::First(done, all) => Ring::Part(*done as f32 / *all as f32),
            Self::Sending(_) | Self::Busy(_) => Ring::Turns,
            _ if self.tone() == Tone::Quiet => Ring::None,
            _ => Ring::Full,
        }
    }
}

/// The ring round the avatar in the rail, which has no room for words.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ring {
    None,
    /// This part of it is filled.
    Part(f32),
    Turns,
    /// Whole, in the colour of the [`Tone`].
    Full,
}

/// The failed sources as the start of a sentence.
fn sources(failed: &[&SyncSource]) -> String {
    let repos = failed.iter().all(|s| matches!(s, SyncSource::Repo { .. }));
    match failed {
        [_] if repos => "1 repository".into(),
        [one] => format!("The {}", name(one).to_lowercase()),
        _ if repos => format!("{} repositories", failed.len()),
        _ => format!("{} sources", failed.len()),
    }
}

/// A source without the owner of its repository.
pub fn name(source: &SyncSource) -> &str {
    let name = sync_text::source(source);
    match source {
        SyncSource::Repo { .. } => name.rsplit('/').next().unwrap_or(name),
        _ => name,
    }
}

const REMOVING: &str = "Removing account";

/// The small drawing before a task.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sign {
    Waits,
    Runs,
    /// Runs, and this part of it is done.
    Part(f32),
    /// It can be undone, and this part of the time is left.
    Undo(f32),
    Over,
    /// GitHub refused a change.
    Refused,
    /// Something is tried again later.
    Failed,
}

/// A task in the tray.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub key: SharedString,
    pub sign: Sign,
    pub title: String,
    /// Where it happens, or how far it is.
    pub place: String,
    /// Why it was refused.
    pub reason: Option<String>,
    pub ended_at: Option<Timestamp>,
    /// The changes it stands for, while they are in the queue.
    pub ids: Vec<ActionId>,
    /// What to undo, before they are.
    pub undo: Option<u64>,
}

impl Row {
    /// `held`: what keeps every task from going on.
    fn new(task: &Task, held: Option<&SyncError>) -> Self {
        // Between two changes of a batch none is being sent.
        let runs = task.state == TaskState::Runs || (task.state == TaskState::Waits && task.sent > 0 && held.is_none());
        let sign = match &task.state {
            TaskState::Over { .. } => Sign::Over,
            TaskState::Refused(_) if matches!(task.what, TaskOf::Source(_)) => Sign::Failed,
            TaskState::Refused(_) => Sign::Refused,
            TaskState::Waits | TaskState::Runs if task.sent > 0 => Sign::Part(task.sent as f32 / task.total as f32),
            _ if runs => Sign::Runs,
            _ => Sign::Waits,
        };
        let counted = task.total > 1 && (runs || task.sent > 0) && sign != Sign::Over;
        let place = match (&task.what, &task.state) {
            _ if counted => format!("{} of {}", task.sent, task.total),
            (TaskOf::Source(_), TaskState::Waits) => match held {
                Some(SyncError::Offline) => "Waits for a connection".into(),
                Some(SyncError::Limit { until }) => format!("Waits until {}", clock(*until)),
                _ => "Waiting".into(),
            },
            (TaskOf::Source(_), TaskState::Refused(e)) => match e {
                SyncError::NoAccess => "No access".into(),
                SyncError::NotFound => "Not on GitHub".into(),
                _ => "Tried again later".into(),
            },
            (TaskOf::Source(source), _) => holds(source).into(),
            (TaskOf::Change { action, .. }, _) => match (task.total, action) {
                (2.., Some(Action::NotificationRead { .. } | Action::NotificationDone { .. })) => "Inbox".into(),
                (1, _) => task.place.clone(),
                (n, _) => format!("{} and {} more", task.place, n - 1),
            },
        };
        let reason = match (&task.what, &task.state) {
            (TaskOf::Change { .. }, TaskState::Refused(SyncError::Other(why))) => {
                Some(format!("{}. Your change was undone here.", why.trim_end_matches('.')))
            }
            (TaskOf::Source(source), TaskState::Refused(e)) => Some(sync_text::source_problem(source, e)),
            _ => None,
        };
        Self {
            key: task.key.clone().into(),
            sign,
            title: title(task, runs),
            place,
            reason,
            ended_at: if let TaskState::Over { at } = task.state { Some(at) } else { None },
            ids: if let TaskOf::Change { ids, .. } = &task.what { ids.clone() } else { Vec::new() },
            undo: None,
        }
    }

    pub fn undo(undo: &Undo, now: Instant) -> Self {
        let [waits, runs, ..] = change(Some(&undo.action), undo.total);
        let left = undo.until.map(|until| until.saturating_duration_since(now).as_secs_f32());
        Self {
            key: format!("undo:{}", undo.id).into(),
            sign: left.map_or(Sign::Runs, |left| Sign::Undo(left / undo.time.as_secs_f32())),
            title: if left.is_some() { waits } else { runs },
            place: left.map_or_else(|| undo.place.clone(), |left| format!("Sends in {} s", left.ceil())),
            reason: None,
            ended_at: None,
            ids: Vec::new(),
            undo: left.map(|_| undo.id),
        }
    }

    pub fn removal(removal: &Removal) -> Self {
        Self {
            key: format!("remove:{}", removal.dir).into(),
            sign: if removal.over { Sign::Over } else { Sign::Runs },
            title: if removal.over { "Account removed" } else { REMOVING }.into(),
            place: removal.login.clone(),
            reason: None,
            // It is not kept under "Earlier".
            ended_at: None,
            ids: Vec::new(),
            undo: None,
        }
    }

    /// The most urgent first.
    fn rank(&self) -> u8 {
        match self.sign {
            Sign::Refused => 0,
            Sign::Failed => 1,
            Sign::Undo(_) => 2,
            Sign::Runs | Sign::Part(_) => 3,
            Sign::Over => 4,
            Sign::Waits => 5,
        }
    }
}

/// The tasks in words, and `more` rows, the most urgent first.
pub fn rows(tasks: &[Task], held: Option<&SyncError>, more: impl IntoIterator<Item = Row>) -> Vec<Row> {
    let mut rows: Vec<Row> = tasks.iter().map(|t| Row::new(t, held)).chain(more).collect();
    rows.sort_by_key(Row::rank);
    rows
}

/// What a source brings.
fn holds(source: &SyncSource) -> &'static str {
    match source {
        SyncSource::Inbox => "Notifications",
        SyncSource::Searches | SyncSource::Repo { .. } => "Issues, pull requests",
        SyncSource::RepoList => "Yours and starred",
        SyncSource::Explore => "Stars of others",
    }
}

fn title(task: &Task, runs: bool) -> String {
    let words = match &task.what {
        TaskOf::Change { action, .. } => change(action.as_ref(), task.total),
        TaskOf::Source(source) => {
            let short = name(source);
            // A repository's name stays as it is; ours start in lower case
            // inside a phrase.
            let inside = if matches!(source, SyncSource::Repo { .. }) { short.to_owned() } else { short.to_lowercase() };
            [format!("Update {inside}"), format!("Updating {inside}"), format!("{short} updated"), format!("{short} not updated")]
        }
    };
    let [waits, running, over, refused] = words;
    match &task.state {
        TaskState::Over { .. } => over,
        TaskState::Refused(_) => refused,
        _ if runs => running,
        _ => waits,
    }
}

/// `n` changes like `action`: when they wait, run, are over, were refused.
fn change(action: Option<&Action>, n: u32) -> [String; 4] {
    let words = |words: [&str; 4]| words.map(str::to_owned);
    let marked = |as_what: &str| match n {
        1 => [format!("Mark as {as_what}"), format!("Marking as {as_what}"), format!("Marked as {as_what}"), format!("Not marked as {as_what}")],
        _ => [
            format!("Mark {n} as {as_what}"),
            format!("Marking {n} as {as_what}"),
            format!("{n} marked as {as_what}"),
            format!("{n} not marked as {as_what}"),
        ],
    };
    let Some(action) = action else {
        return words(["Send change", "Sending change", "Change sent", "Change not sent"]);
    };
    match action {
        Action::Comment { .. } => words(["Send comment", "Sending comment", "Comment sent", "Comment not sent"]),
        Action::SetState { state: IssueState::Open, .. } => words(["Reopen", "Reopening", "Reopened", "Not reopened"]),
        Action::SetState { .. } => words(["Close", "Closing", "Closed", "Not closed"]),
        Action::SetLabels { .. } => words(["Update labels", "Updating labels", "Labels updated", "Labels not updated"]),
        Action::SetAssignees { .. } => {
            words(["Update assignees", "Updating assignees", "Assignees updated", "Assignees not updated"])
        }
        Action::SubmitReview { event: ReviewEvent::Approve, .. } => {
            words(["Send approval", "Sending approval", "Approved", "Approval not sent"])
        }
        Action::SubmitReview { event: ReviewEvent::RequestChanges, .. } => {
            words(["Request changes", "Requesting changes", "Changes requested", "Changes not requested"])
        }
        Action::SubmitReview { event: ReviewEvent::Comment, .. } => {
            words(["Send review", "Sending review", "Review sent", "Review not sent"])
        }
        Action::ReplyThread { .. } => words(["Send reply", "Sending reply", "Reply sent", "Reply not sent"]),
        Action::ResolveThread { resolved: true, .. } => {
            words(["Resolve thread", "Resolving thread", "Thread resolved", "Thread not resolved"])
        }
        Action::ResolveThread { resolved: false, .. } => {
            words(["Reopen thread", "Reopening thread", "Thread reopened", "Thread not reopened"])
        }
        Action::Merge { .. } if n == 1 => words(["Merge", "Merging", "Merged", "Not merged"]),
        Action::Merge { .. } => [
            format!("Merge {n} pull requests"),
            format!("Merging {n} pull requests"),
            format!("{n} pull requests merged"),
            format!("{n} pull requests not merged"),
        ],
        Action::NotificationRead { .. } => marked("read"),
        Action::NotificationDone { .. } => marked("done"),
    }
}

#[cfg(test)]
mod tests {
    use fl_types::{Action, MergeMethod, SourceStatus, SyncError, SyncSource, SyncStatus, Task, TaskOf, TaskState};

    use super::{Ring, Row, Sign, State, Tone, Work, rows};
    use crate::text::clock;

    /// Five pinned repositories, all current.
    fn status() -> SyncStatus {
        let repos = ["o/relay", "o/docs", "o/desktop", "o/site", "o/tokens"].into_iter().enumerate();
        let repos = repos.map(|(id, name)| SyncSource::Repo { id: id as i64, name: name.into() });
        SyncStatus {
            last_synced_at: Some(1),
            pending_actions: 0,
            failed_actions: 0,
            error: None,
            problem: None,
            repos_synced: 5,
            repos_pinned: 5,
            sources: [SyncSource::Inbox, SyncSource::Searches, SyncSource::RepoList, SyncSource::Explore]
                .into_iter()
                .chain(repos)
                .map(|source| SourceStatus { source, last_synced_at: Some(1), error: None, running: false })
                .collect(),
        }
    }

    fn failed(sources: &[usize]) -> SyncStatus {
        let mut s = status();
        for &ix in sources {
            s.sources[ix].error = Some(SyncError::NoAccess);
        }
        s
    }

    #[track_caller]
    fn says(status: &SyncStatus, line: &str, sentence: &str, tone: Tone) {
        let state = State::new(Some(status), false, &[], &Work::default());
        assert_eq!((state.line().as_str(), state.sentence().as_str(), state.tone()), (line, sentence, tone));
    }

    #[test]
    fn each_state_has_its_words() {
        assert_eq!(State::new(None, false, &[], &Work::default()).line(), "Loading…");
        says(&status(), "Up to date", "Up to date", Tone::Quiet);
        says(&SyncStatus { last_synced_at: None, ..status() }, "Not synced yet", "Not synced yet", Tone::Quiet);
        says(&SyncStatus { repos_synced: 2, ..status() }, "Syncing 2 of 5", "Syncing 2 of 5", Tone::Quiet);
        says(&SyncStatus { pending_actions: 1, ..status() }, "Sending 1 change", "Sending 1 change", Tone::Quiet);
        says(&SyncStatus { pending_actions: 3, ..status() }, "Sending 3 changes", "Sending 3 changes", Tone::Quiet);

        let offline = SyncStatus { problem: Some(SyncError::Offline), ..status() };
        says(&offline, "Offline", "Offline. Showing saved data", Tone::Off);
        says(&SyncStatus { pending_actions: 1, ..offline.clone() }, "Offline, 1 waiting", "Offline. 1 change waits", Tone::Off);
        says(&SyncStatus { pending_actions: 3, ..offline }, "Offline, 3 waiting", "Offline. 3 changes wait", Tone::Off);

        let until = 1_790_000_000;
        let paused = format!("Paused until {}", clock(until));
        says(&SyncStatus { problem: Some(SyncError::Limit { until }), ..status() }, &paused, &paused, Tone::Warn);
        let stopped = SyncStatus { problem: Some(SyncError::Other("disk full".into())), ..status() };
        says(&stopped, "Sync stopped", "Sync stopped", Tone::Warn);

        says(&failed(&[4]), "1 not synced", "1 repository did not sync", Tone::Warn);
        says(&failed(&[4, 5]), "2 not synced", "2 repositories did not sync", Tone::Warn);
        says(&failed(&[0]), "1 not synced", "The inbox did not sync", Tone::Warn);
        says(&failed(&[0, 4]), "2 not synced", "2 sources did not sync", Tone::Warn);
        // Explore is optional.
        says(&failed(&[3]), "Up to date", "Up to date", Tone::Quiet);

        says(&SyncStatus { failed_actions: 1, ..status() }, "1 not saved", "1 change was not saved", Tone::Bad);
        says(&SyncStatus { failed_actions: 2, ..status() }, "2 not saved", "2 changes were not saved", Tone::Bad);
        says(&SyncStatus { error: Some("Sign in again.".into()), ..status() }, "Sign in to sync", "Sign in to sync", Tone::Bad);
        assert_eq!(State::new(Some(&status()), true, &[], &Work::default()), State::SignedOut);
        assert_eq!(State::new(Some(&status()), false, &["bob"], &Work::default()).line(), "bob needs you");
        assert_eq!(State::new(Some(&status()), false, &["bob", "eve"], &Work::default()).line(), "2 accounts need you");
    }

    #[test]
    fn the_ring_shows_the_state_in_the_rail() {
        let ring = |s: SyncStatus| State::new(Some(&s), false, &[], &Work::default()).ring();
        assert_eq!(ring(status()), Ring::None);
        assert_eq!(ring(SyncStatus { repos_synced: 2, ..status() }), Ring::Part(0.4));
        assert_eq!(ring(SyncStatus { pending_actions: 1, ..status() }), Ring::Turns);
        assert_eq!(ring(SyncStatus { problem: Some(SyncError::Offline), ..status() }), Ring::Full);
        assert_eq!(ring(SyncStatus { failed_actions: 1, ..status() }), Ring::Full);
    }

    /// From the bottom of the table to the top: each step takes away what won.
    #[test]
    fn the_most_important_state_wins() {
        let mut s = SyncStatus {
            pending_actions: 3,
            failed_actions: 1,
            repos_synced: 2,
            problem: Some(SyncError::Limit { until: 5 }),
            ..failed(&[4])
        };
        let state = |s: &SyncStatus, signed_out, others: &[&str]| State::new(Some(s), signed_out, others, &Work::default());
        assert_eq!(state(&s, true, &["bob"]), State::SignedOut);
        assert_eq!(state(&s, false, &["bob"]), State::Refused(1));
        s.failed_actions = 0;
        assert_eq!(state(&s, false, &["bob"]), State::Failed(1, "1 repository".into()));
        s.sources = status().sources;
        assert_eq!(state(&s, false, &["bob"]), State::Account("bob".into()));
        assert_eq!(state(&s, false, &[]), State::Paused(5));
        s.problem = Some(SyncError::Offline);
        assert_eq!(state(&s, false, &[]), State::Offline(3));
        s.problem = None;
        assert_eq!(state(&s, false, &[]), State::Sending(3));
        s.pending_actions = 0;
        assert_eq!(state(&s, false, &[]), State::First(2, 5));
        s.repos_synced = 5;
        assert_eq!(state(&s, false, &[]), State::Current);
    }

    fn task(action: Action, total: u32, sent: u32, state: TaskState) -> Task {
        let ids = (0..i64::from(total - sent)).collect();
        Task { key: "k".into(), what: TaskOf::Change { action: Some(action), ids }, place: "relay #12".into(), total, sent, state }
    }

    fn sync(source: SyncSource, state: TaskState) -> Task {
        Task { key: "s".into(), what: TaskOf::Source(source), place: String::new(), total: 1, sent: 0, state }
    }

    fn relay() -> SyncSource {
        SyncSource::Repo { id: 1, name: "o/relay".into() }
    }

    fn merge() -> Action {
        Action::Merge { pr_id: 1, method: MergeMethod::Squash }
    }

    fn done() -> Action {
        Action::NotificationDone { id: "1".into() }
    }

    /// (sign, title, place) of one task.
    fn row(task: Task, held: Option<SyncError>) -> (Sign, String, String) {
        let row = rows(&[task], held.as_ref(), []).remove(0);
        (row.sign, row.title, row.place)
    }

    #[track_caller]
    fn reads(task: Task, held: Option<SyncError>, sign: Sign, title: &str, place: &str) {
        assert_eq!(row(task, held), (sign, title.to_owned(), place.to_owned()));
    }

    #[test]
    fn a_task_reads_by_its_state() {
        use TaskState::{Over, Refused, Runs, Waits};
        reads(task(merge(), 1, 0, Waits), None, Sign::Waits, "Merge", "relay #12");
        reads(task(merge(), 1, 0, Runs), None, Sign::Runs, "Merging", "relay #12");
        reads(task(merge(), 1, 1, Over { at: 1 }), None, Sign::Over, "Merged", "relay #12");
        let refused = task(merge(), 1, 0, Refused(SyncError::Other("GitHub 405: a check failed.".into())));
        reads(refused.clone(), None, Sign::Refused, "Not merged", "relay #12");
        assert_eq!(rows(std::slice::from_ref(&refused), None, [])[0].reason.as_deref(), Some("GitHub 405: a check failed. Your change was undone here."));
        let unreadable = Task { what: TaskOf::Change { action: None, ids: vec![1] }, ..refused };
        reads(unreadable, None, Sign::Refused, "Change not sent", "relay #12");

        reads(task(merge(), 4, 0, Waits), None, Sign::Waits, "Merge 4 pull requests", "relay #12 and 3 more");
        reads(task(done(), 48, 0, Waits), None, Sign::Waits, "Mark 48 as done", "Inbox");
        reads(task(done(), 48, 12, Runs), None, Sign::Part(0.25), "Marking 48 as done", "12 of 48");
        // Between two of them none is being sent.
        reads(task(done(), 48, 12, Waits), None, Sign::Part(0.25), "Marking 48 as done", "12 of 48");
        reads(task(done(), 48, 12, Waits), Some(SyncError::Offline), Sign::Part(0.25), "Mark 48 as done", "12 of 48");
        reads(task(done(), 48, 48, Over { at: 1 }), None, Sign::Over, "48 marked as done", "Inbox");

        reads(sync(relay(), Runs), None, Sign::Runs, "Updating relay", "Issues, pull requests");
        reads(sync(relay(), Waits), None, Sign::Waits, "Update relay", "Waiting");
        reads(sync(relay(), Waits), Some(SyncError::Offline), Sign::Waits, "Update relay", "Waits for a connection");
        reads(sync(SyncSource::Inbox, Over { at: 1 }), None, Sign::Over, "Inbox updated", "Notifications");
        let gone = sync(relay(), Refused(SyncError::NoAccess));
        reads(gone.clone(), None, Sign::Failed, "relay not updated", "No access");
        let why = "GitHub does not let you see o/relay any more. Unpin it or ask for access.";
        assert_eq!(rows(&[gone], None, [])[0].reason.as_deref(), Some(why));
    }

    #[test]
    fn the_most_urgent_task_is_first() {
        use TaskState::{Over, Refused, Runs, Waits};
        let refused = Refused(SyncError::Other("no".into()));
        let tasks = [
            sync(relay(), Waits),
            sync(relay(), Over { at: 1 }),
            sync(relay(), Runs),
            sync(relay(), Refused(SyncError::NotFound)),
            task(done(), 1, 0, refused),
        ];
        let undo = Row { sign: Sign::Undo(0.5), ..rows(&tasks[..1], None, []).remove(0) };
        let signs: Vec<Sign> = rows(&tasks, None, [undo]).iter().map(|r| r.sign).collect();
        assert_eq!(signs, [Sign::Refused, Sign::Failed, Sign::Undo(0.5), Sign::Runs, Sign::Over, Sign::Waits]);
    }

    /// The engine does not know these yet, or at all.
    #[test]
    fn undo_and_removal_are_in_the_line() {
        let line = |s: &SyncStatus, undo, removing| {
            State::new(Some(s), false, &[], &Work { tasks: &[], undo, removing }).line()
        };
        assert_eq!(line(&status(), 2, 0), "Sending 2 changes");
        let offline = SyncStatus { pending_actions: 1, problem: Some(SyncError::Offline), ..status() };
        assert_eq!(line(&offline, 2, 0), "Offline, 3 waiting");
        assert_eq!(line(&status(), 0, 1), "Removing account");
    }

    /// Without changes of the user, the line names what they asked for.
    #[test]
    fn a_source_that_was_asked_for_is_in_the_line() {
        let line = |tasks: &[Task]| State::new(Some(&status()), false, &[], &Work { tasks, ..Work::default() }).line();
        assert_eq!(line(&[sync(SyncSource::Searches, TaskState::Runs)]), "Updating searches");
        assert_eq!(line(&[sync(relay(), TaskState::Waits), sync(SyncSource::Inbox, TaskState::Runs)]), "2 tasks left");
        assert_eq!(line(&[sync(relay(), TaskState::Over { at: 1 })]), "Up to date");
    }
}
