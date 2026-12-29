# Plan 2 of 3: sync, engine and interface

Date: 2026-12-24. Status: steps 1-8 are built, each with an "As built" note.
Not merged yet: see `docs/HANDOFF.md`.

## Goal

1. What you look at is fresh: opening a pull request shows its current checks.
2. Forkline tells the truth about sync: what is current, what failed, and what
   still waits to be sent.
3. Sync does less work when nothing happens.
4. The sync code is easier to change: see "Code quality".

Not in this phase: GitHub Enterprise, a combined inbox, sync while the app is
closed, webhooks.

## How it works today

`Engine::run_sync` (`crates/fl-sync/src/engine.rs`) wakes every 10 s and runs
whatever is due, one after the other: repositories and stars (30 min),
notifications (60 s or GitHub's `X-Poll-Interval`), each pinned repository
(5 min), searches (5 min), Explore (30 min). `run_actions` sends the user's
own changes in its own loop. The footer (after plan 1: `SyncWatch`) shows one
line of status.

## What is wrong

Found by reading the code on 2026-12-24. Nothing here was reproduced in the
running app yet; each fix starts with a failing test.

| # | Problem | Cause |
|---|---|---|
| 1 | **Checks and "can be merged" go stale.** | A finished check run does not move a pull request's `updatedAt`, and the pull request sync only takes items whose `updatedAt` is newer (`sync/deep.rs`). `Engine::refresh` solves this, but only the batch merge calls it. |
| 2 | **Labels or contributors can stay missing.** | `list_cached` saves the ETag before the caller saves the data. If the next request fails, the data is lost, and GitHub answers "304 not modified" from then on, until the list changes. All callers of `list_cached` have this: labels, contributors, own and starred repositories, following. |
| 3 | **A repository's error disappears after about 10 s.** | A failed repository is stamped as synced, and the next pass, with nothing due, clears the error. The same for a failed search. |
| 4 | **"Synced 12 s ago" says too much.** | It is the newest of all timestamps, usually the notification poll. Pull requests can be 5 minutes old. |
| 5 | **Some inbox rows cannot be opened.** | A notification is linked to its issue only at the moment the notification list is fetched. On a first run that is before the issues arrive. Nothing links it later, unless the list changes. For a repository that is not pinned, the issue is never fetched for the notification. |
| 6 | **No way to sync now.** | `wake()` only starts a pass; it makes nothing due. |
| 7 | **A long first sync blocks the inbox.** | All sources share one loop, and repositories go in no useful order. |
| 8 | **One number for separate limits.** | GitHub counts REST and GraphQL separately. `Github.rate` keeps only the last answer, so a low REST budget can pause GraphQL and the other way round. |
| 9 | **Work without a reason.** | Every 10 s a pass reports a change even if there was none, and the footer redraws the window every second. In a first sync every page reloads every open view. |
| 10 | **Raw error text; no offline state.** | Errors go to the screen as `network: …`. |

## Decisions

- Each source has its own state: last success, last failure, reason. The
  summary is worked out from those, never stored.
- Requests stay one at a time within a source. GitHub asks clients not to send
  many requests at once. Only the inbox gets its own loop (step 5).
- Migrations only add (`0014`), as before.
- GitHub answers a conditional request with 304 without counting it against
  the main limit (REST best practices), so polling REST lists stays cheap.
  GraphQL has no such answer, so refreshes there need a limit.

Decided by the user on 2026-12-24:

| | Question | Decision |
|---|---|---|
| S1 | Fetch an item again when you open it? | Yes, if it is older than 60 s. The cached one shows at once; the new one replaces it when it arrives. |
| S2 | Fetch the issue behind a notification from a repository you did not pin? | Yes, only that one item. Then every inbox row opens. |
| S3 | Key for "Sync now"? | `F5`, the Windows habit. It is free today. Also in Ctrl+K and in the sync panel. |

## Code quality

Clean-up happens in the step that changes the code anyway, as its own commit
before the behaviour change, so a review can tell the two apart. The existing
tests must pass unchanged after a clean-up commit.

| | Today | After | Step |
|---|---|---|---|
| Q1 | The keys of `sync_state` are strings written in 4 files and 2 SQL queries (`"search"`, `"notifications"`, `'repo:' \|\| id`). A typo gives an empty state, not an error. | One `SourceKey` type in `fl-db` with the only `state` / `save_state`. | 2 |
| Q2 | `sync_due` (96 lines) repeats the same block for repositories, searches and Explore: run, stop the pass on four error kinds, else note the error and stamp the source (`engine.rs:533`, `552`, `570`). | One `run_source(key, future)` and `Error::stops_the_pass()`. `sync_due` only lists what runs, in which order. | 2 |
| Q3 | `list_cached` splits one fact (data and ETag) over two writes. It caused problem 2. | The caller cannot save one without the other: `list_cached` takes the write as a closure and runs it in the same transaction. | 1 |
| Q4 | `Engine` (735 lines) does sign-in, the action worker, the sync loop and the status. | `engine/auth.rs`, `engine/actions.rs`, `engine/schedule.rs`, `engine/status.rs`. Move only, no change of behaviour. | 2, first commit |
| Q5 | `write_pr` (162 lines) writes details, reviews, threads, checks and commits in one function. | One function for each table. | 3 |
| Q6 | The status is one struct with a text error. | `SourceStatus` with an error kind; the text is made in one place in `fl-app`. | 2 |
| Q7 | 26 module comments in 20 files name the "agent" that wrote the file in Phase 1 ("Owner: agent 3"). | Say what the module is for. | 2 for `fl-sync` and `fl-db`, 8 for the rest |

Not worth it: a general job scheduler, a trait for sources, a mock clock for
the whole engine. There are five sources and one loop.

## Steps

One pull request per step. Each fix starts with a failing test in
`crates/fl-sync/tests/sync.rs` against the mock server.

### 1. Save the ETag with its data (problem 2)

`list_cached` writes the items and the new state in one transaction (Q3). Five
callers. Data that is already missing: clear the saved
`labels` and `contributors` ETags once in migration `0014`.

**Verify:** a test where the overview request fails once; the labels are there
after the next pass.

**As built (2026-12-24):**

- `list_cached` returns whether the list changed. Own and starred repositories
  are now two transactions, one per list, so a failed star list no longer
  loses the own list.
- Each step is its own pull request, so each step that changes the schema gets
  its own migration. `0014` only clears the ETags; steps 2 to 4 use the next
  numbers where this plan says `0014`.
- Not repaired: an issue that was synced while its label was missing gets the
  label when the issue changes next.

### 2. State per source (problems 3, 4, 10)

- `sync_state` gets `failed_at` and `error`. A failure no longer touches
  `last_synced_at`; "due" uses the later of the two, so a broken repository is
  still tried only every 5 minutes. A success clears the error.
- `SyncStatus` gets `sources: Vec<SourceStatus>` (inbox, searches, Explore,
  and each pinned repository; name, last success, error, running). At most 100
  rows, as every query.
- The summary time is the **oldest** of inbox, searches and pinned
  repositories.
- Error kinds instead of text: offline, limit, no access, not found, other.
  The interface chooses the words. Offline comes from a failed connection, not
  from a separate network check.

**Verify:** tests: the error stays until that source succeeds; one broken
repository does not change the state of the others; offline and back.

**As built (2026-12-25):**

- Migration `0015`. It also adds `due`: "sync now" marks a source without
  losing the time of its last success.
- The repository list (own and starred) is a fifth kind of source, and Explore
  has its own row and its own 30 minutes.
- Offline and the limit are states of all of sync, not of the source that met
  them: `SyncStatus.problem`. That source stays due and is asked again when
  sync goes on. `SyncStatus.error` keeps its one meaning, "sign in again, and
  why", because the sign-in tests read it.
- A source that is asked every 30 minutes is tried again 5 minutes after a
  failure.
- A pinned repository whose first sync failed counts as tried, so "Syncing 4
  of 5 repositories" ends.

### 3. Fresh when you look (problems 1, 6)

- Opening an item calls `Engine::refresh([id])` if it was fetched more than
  60 s ago. `issues` gets `fetched_at` (`0014`); `write_issue` sets it.
- While an open pull request has running checks, refresh it every 30 s, and
  stop when it closes, the checks end, or the window is not visible.
- When the window becomes active after 60 s or more, run a pass.
- `sync_now()`: makes every source due and wakes the loop. The inbox still
  respects `X-Poll-Interval`.
- Two calls for the same item at once become one.

Measure the GraphQL cost of one refresh with `rateLimit { cost }` and write it
here before choosing the 30 s.

**Verify:** tests with a check that finishes while `updatedAt` stays the same;
no request while the window is hidden; `open_cached_item_ms` stays under 30.

**Measured cost (2026-12-25, `rateLimit { cost }` in GitHub's answer; the
limit is 5,000 points an hour):**

| Request | Points |
|---|---|
| Refresh of one pull request | 1 |
| 10 pull requests at once (also a page of a repository's pull requests) | 6 |
| A page of 50 issues | 2 |
| Overview of a repository, one search | 1 each |

A pinned repository costs 9 points every 5 minutes, 108 an hour. With 10 of
them and the searches, sync takes about 1,120 points an hour (22 %). A pull
request with running checks on show adds at most 120, an opened item 1, "Sync
now" about 95. So 30 s is fine. Without any of this, about 23 pinned
repositories alone take half of the limit.

**As built (2026-12-25):**

- Migration `0016` adds `issues.fetched_at`.
- The reading pane asks (`views/reading/fresh.rs`), when it is drawn: only the
  item on show is, so a cached view behind another one asks for nothing. An
  item must be on show for 300 ms first, so `J` `J` `J` through a queue asks
  only for the last one.
- "Opened" also means: gone back to, and on show when the window becomes
  active after 60 s or more.
- Checks run while the combined state is pending or any check has not
  completed: one failed check already sets the combined state.
- `Engine::refresh` runs one call after the other, and not during a limit. The
  second call for an item waits for the first and sends nothing.
- "Sync now" also fetches the item on show. It leaves the inbox out: that is
  asked every minute anyway.
- The pass when the window becomes active only starts what is due, at most 10 s
  sooner than the loop would. Fetching the item on show is what helps there.
- `open_cached_item_ms`: 6.0 ms at the top of the stack, 5.9 before it
  (budget 30; see step 8).

### 4. Every inbox row opens (problem 5)

- `write_issue` links waiting notifications of the same repository and number.
  Migration `0014` stores the number (`subject_number`) and links existing
  rows once.
- After the notification poll, fetch the items that are still unknown, in
  batches of 10 through the existing `fetch_nodes`, newest first, at most 50 a
  poll. An item GitHub refuses is marked, so it is not asked for again.
- Releases, discussions and other subjects have no page in Forkline. Their row
  offers "Open on GitHub", as today.

**Verify:** tests: notification first and issue later; an unpinned repository;
a deleted item is asked for once.

**As built (2026-12-25):**

- Migration `0017`. The number of an existing thread without an item was never
  stored, so the migration can only fill it in for threads that have their
  item. It drops the inbox's `Last-Modified`: the next poll reads the inbox
  again (150 threads) and links or fetches what is missing.
- `fetch_nodes` needs node ids, and a thread has only a repository and a
  number. One query before it asks for the ids of all 50 (1 point). An item
  that is gone fails alone there; in `fetch_nodes` it would fail its batch.
- Only "not found" and "no access" mark an item. After any other error the
  inbox shows the error, and the next poll asks again.
- A mark stays, also if you get access later. The row then opens when the item
  syncs some other way.
- Only threads in the inbox count, not done or snoozed ones.
- A row without its item shows the number, and "Open on GitHub" opens that
  issue or pull request, not the repository.

### 5. The inbox does not wait (problems 7, 8)

- Notifications get their own loop, so at most two requests run at a time.
- Order of repositories: never synced first, then the one on screen, then the
  oldest.
- `Github.rate` holds one entry per `x-ratelimit-resource`. A low budget
  pauses only that API. A `retry-after` (secondary limit) still pauses
  everything.

**Verify:** tests: the inbox updates during a long first sync; an empty REST
budget does not stop GraphQL.

As built:

- "At most two requests" is about the two loops. Refreshes of the item on show
  and the user's own changes run beside them, as before.
- The searches run before the repositories. The next repository is chosen when
  the one before it ends, so a repository pinned during a long pass is next,
  and the searches would otherwise wait for all of a first sync.
- "The one on screen" is the repository's page, or a list filtered to it. An
  open issue or pull request is fetched on its own (step 3).
- A source is skipped, and stays due, while an API it needs rests. A
  repository needs both, because its labels (REST) must be there before its
  issues (GraphQL). While GraphQL rests, the inbox still updates, and its
  unknown items wait for the next poll.
- `Github` keeps the limits, so every answer counts at once, also those to the
  user's own changes.
- The user's own changes still wait while either API rests, as before: which
  API a change needs is only known in the action queue. The status line shows
  the limit in that case too, with the later of the two times.

### 6. Quiet when idle (problem 9)

- A pass reports a change only when something changed.
- `Store` joins changes within 200 ms into one, so a first sync does not
  reload every view for every page.
- The status line redraws each second only while it shows seconds, then each
  minute. It redraws itself, not the window, if GPUI allows it.

**Verify:** a test that an idle pass emits nothing; frames drawn in one idle
minute, before and after.

As built:

- The write of an issue or pull request compares its stored rows before and
  after, without `fetched_at`. A new name or avatar of a user counts only with
  the next real change.
- A source that synced reports the state of sync, because its time changed.
  With the inbox due every minute, that is one report a minute, and it reads
  only the status, not the lists. What is in memory (offline, a limit, the
  Explore note) is reported when it differs from the last report.
- `Store` sends the first change at once and joins those of the next 200 ms.
  A change the user makes does not wait when nothing else is going on.
- Snoozed threads came back only because the lists were read again all the
  time. The inbox pass now ends the snoozes whose time has come and reports
  that.
- The status is read when something changed, no longer every 10 s, also that
  of the other accounts.
- Each minute the window redraws, not only the status line. GPUI draws a view
  on its own only if its parents are cached, which no view here is. The ages in
  the lists ("5 min") need that redraw anyway.
- Frames in an idle minute (2026-12-26, offline, on fake data): 1, before it
  61. The processor time is the same, about 0.8 s a minute. A minute of real
  sync is not measured.

### 7. The sync interface

The user asked on 2026-12-24 for a tray that shows everything while it
happens: sending, updating, deleting. It takes the place of the "sync panel"
this step had before. Mockup with every state:
`docs/design/mockups/activity-tray.html`.

Decided by the user on 2026-12-24:

| | Question | Decision |
|---|---|---|
| T1 | Where is the tray? | On the sidebar, as branches on a line that rises from the avatar. It covers nothing, is where the sync state already is, and is the line of the logo. Not picked: a pill that floats over the page, one line in the title bar (both are in the mockup of commit `e342d06`). |
| T2 | Does the routine sync show as a task? | No. It runs every minute and would never let the tray rest. The first sync, "Sync now" and a failure do show. |
| T3 | Can you cancel a change that still waits, for example offline? | Yes, until it is being sent. |
| T4 | Does the text of a cancelled comment go back into the reply field? | Yes, if that field is empty. |

**What a task is:** every change in the action queue; what runs outside it
(first sync, "Sync now", removing an account); and the 6 seconds in which
"Done all" and Approve can be undone. The Undo beside the list and the button
stays.

**A task in the tray:** waits (small ring), runs (turning ring, or a ring that
fills when the count is known), is over (check mark, for 3 s) or was refused
(red cross, until `Try again` or `Discard`). Changes made in one go are one
task: "Marking 48 as done, 31 of 48". The closed tray shows at most three and
"2 more"; the most urgent is nearest to the avatar.

**What the engine has to add:** which action is being sent now, and what was
sent lately. A finished action leaves the queue at once, so the last ones are
kept in memory, not in the database.

**Cancel (T3)** is a new `queue::cancel`, beside `discard`: in one transaction,
roll the change back and delete the row, only if it is `pending` and not
`in_flight`. If the worker took it a moment before, nothing happens and the
tray shows it as running. Changes made in one go are cancelled together, and
only before the first of them is sent. `run_actions` stays as it is.

- A change that waits after a network error may have reached GitHub all the
  same. After a cancel, refresh that item (`Engine::refresh`), so that the page
  shows what GitHub has. A notification comes back with the next poll.
- `own` keeps the last value GitHub confirmed when a newer change of the same
  field replaces an older one. Cancelling the newer one goes back to that
  value, not to the older change.
- The text goes back to where it was written (T4), so `queue::cancel` returns
  the action it dropped. A comment and the text of a review go to the reply
  field, a reply in a review thread to the field of that thread, and the inline
  comments of a review back to the drafts (`Drafts::restore`, as Undo does).
- Today the reply text lives only in the pane that shows the item
  (`shown.reply`). If another item is on show, `Drafts` keeps the text for the
  session, and the field opens with it when the item is opened again.
- If something is already written in that field, it stays, and the text of the
  cancelled comment is dropped. `Discard` of a refused change stays as it is.

**Account block** (bottom of the sidebar; in the rail, the ring and the
tooltip):

| State | Line under the name | Ring round the avatar |
|---|---|---|
| All current | Up to date | none |
| First sync | Syncing 2 of 5 | fills by repository |
| Your changes on the way | Sending 3 changes | none |
| No connection | Offline. Showing saved data | grey |
| GitHub limit | Paused until 14:20 | amber |
| A source failed | 1 repository did not sync | amber |
| A change was refused | 1 change was not saved | red |
| Signed out | Sign in to sync | red |

The most important state wins, from the bottom of the table to the top.

The line has room for about 18 characters at the normal text size. Longer
texts of the table are for the head of the opened tray; the line gets a short
form: "1 not saved", "Offline, 3 waiting".

**Opened tray** (click the tray or the line, `Ctrl+J`): what plan 1 only moved
gets one home.

- The state in one sentence, and `Sync now`.
- The tasks: refused ones with their reason, `Try again` and `Discard`; then
  what runs, what waits, and the last ones that are over.
- Sources, folded: inbox, searches, each repository, with "2 min ago" or the
  reason it failed.

**In place:** a pull request that is being fetched again shows it at its
checks, not as a spinner over the page. A repository that failed says so on
its own page.

Error messages say what happened and what to do, for example: "GitHub does not
let you see tidepool/relay any more. Unpin it or ask for access."

**Verify:** a UI test for each row of the table; captures in dark, light and
High contrast; the sign-in and two-account tests from plan 1 still pass. For
cancel: a waiting change of each kind is rolled back and never sent; one that
is being sent is not touched; two changes of one field; the text comes back
with the item on show, with another one on show, and not over newer text.

As built:

- The engine watches its own requests, in the one place that sends them, so
  `run_actions` did not change. "In one go" means the same kind of change in
  the same second; that needs no new column.
- What the app holds back itself (the 6 seconds of "Done all" and Approve) is
  in `Undos`, one for each account. The panel's Undo does the same as the one
  beside the list and the button. The removal of an account is a task of
  `Accounts`; if it fails, that is still a notice.
- A click on the name or the avatar opens the account menu, as before. The
  line under the name, the tray, `Ctrl+J` and "Activity" in the menu open the
  panel.
- The ring round the avatar is only in the rail, where there is no line. It
  also turns while changes are sent, because the rail has no branches.
- A source that failed is amber in the tray too, not red. Red is for the
  user's own changes and for signing in.
- One more state: "bob needs you" (amber), when another account of the user
  has a problem. The panel says what it is.
- The first sync of a repository has no count, unlike in the mockup, because
  the engine does not know the total. "Retry all" and "Discard all" are gone,
  as in the mockup.
- `queue::cancel` goes back as the plan says. After it, "Done" is also no
  longer marked as done here, and a cancelled merge of several pull requests
  gives no "Merged".
- The text of a cancelled comment returns without taking the focus. A reply in
  a review thread waits until the diff is on show and no other reply box is
  open. A second cancelled text for the same field is dropped.
- At the checks, the ring takes the place of their dot. A pull request without
  checks shows none. The page of a repository says why it did not sync only
  while the repository is pinned.
- The Explore note of the old account block (`SyncStatus.note`) is gone: the
  panel says at the source why it failed.

### 8. Close

`DESIGN.md` (states and words), a bench run, `docs/HANDOFF.md`, new thread for
plan 3.

**As built (2026-12-26):**

- `DESIGN.md` has "Sync and activity": the states, their words and colours, and
  the words of a task.
- The bench run compared `main` before the stack (`93e9983`) with its top
  (`daed220`). No budget was missed and no value differs by more than the
  spread between rounds. The table is in step 8 of `refresh-plan.md`.
- The review of the whole stack found one more fault: an item that GitHub read
  just before it took a change of the user could bring the old state back. When
  a change went out during `Engine::refresh`, the item is now asked for again.

## Risks

- **GraphQL budget.** Steps 3 and 4 add requests. Stop and ask if a normal day
  of use would take more than half of the hourly limit.
- **Lost changes.** `run_actions` and its queue stay as they are, except for
  `queue::cancel` in step 7 (T3) and, agreed on 2026-12-26, the lookup of a
  text whose answer was lost (migration 0018). If a step seems to need
  another change there, stop and ask.
- **Not testable here:** two real accounts. The tests cover it.
