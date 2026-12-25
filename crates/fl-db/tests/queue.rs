mod common;

use common::fresh;
use fl_db::{Db, queries};
use fl_types::{CheckState, IssueState, PageReq, QueueGroup, QueueKind, QueueQuery, QueueRow, RowReason};

/// Repos 1 and 2; issues 1..=6; viewer `me`.
fn seed(db: &Db) {
    db.write(|c| {
        c.execute_batch(
            "INSERT INTO settings VALUES ('viewer', '{\"id\":1,\"login\":\"me\"}');
             INSERT INTO users(id, login) VALUES (1, 'me'), (2, 'bob');
             INSERT INTO repos(id, node_id, owner, name, updated_at, pinned) VALUES (1,'R','o','a',0,1), (2,'R','o','b',0,1);
             INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,author_id,created_at,updated_at,last_viewed_at) VALUES
               (1,'I',1,1,0,'open','i1',1,0,10,NULL),
               (2,'I',1,2,1,'open','p2',2,0,20,NULL),
               (3,'I',2,1,1,'open','p3',2,0,30,30),
               (4,'I',2,2,0,'closed','i4',1,0,40,NULL),
               (5,'I',2,3,1,'merged','p5',2,0,50,NULL),
               (6,'I',2,4,1,'open','p6',NULL,0,60,0);
             INSERT INTO pr_details(issue_id,base_ref,head_ref,base_oid,head_oid,check_state) VALUES
               (2,'m','h','b','h','SUCCESS'), (3,'m','h','b','h','ERROR'), (6,'m','h','b','h',NULL);
             INSERT INTO pr_review_requests VALUES (3, 'me'), (2, 'bob'), (5, 'me'), (6, 'me');",
        )
    })
    .unwrap();
}

fn seed_inbox(db: &Db) {
    db.write(|c| {
        c.execute_batch(
            "INSERT INTO notifications(id,repo_id,subject_type,issue_id,title,reason,unread,done,updated_at) VALUES
               ('sub',1,'Issue',1,'t','subscribed',1,0,100),
               ('men',1,'Issue',1,'t','mention',1,0,90),
               ('team',2,'PullRequest',3,'t','team_mention',0,0,95),
               ('rev',2,'PullRequest',3,'t','review_requested',1,0,50),
               ('asg',1,'Issue',1,'t','assign',1,0,70),
               ('aut',2,'PullRequest',6,'t','author',1,0,60),
               ('unk',1,'Issue',1,'t','weird_reason',1,0,200),
               ('done',1,'Issue',1,'t','mention',1,1,300),
               ('rel',2,'Release',NULL,'t','subscribed',1,0,10);",
        )
    })
    .unwrap();
}

fn q(kind: QueueKind, repo_id: Option<i64>) -> QueueQuery {
    QueueQuery { kind, repo_id, flat: false }
}

fn rows(db: &Db, q: QueueQuery) -> Vec<QueueRow> {
    db.read(|c| queries::queue::page(c, &q, None, PageReq { offset: 0, limit: 100 }))
        .unwrap()
        .items
}

fn keys(rows: &[QueueRow]) -> Vec<&str> {
    rows.iter().map(|r| r.key.as_str()).collect()
}

#[test]
fn inbox_groups_and_order() {
    let (_d, db) = fresh();
    seed(&db);
    seed_inbox(&db);
    let r = rows(&db, q(QueueKind::Inbox, None));
    // Done 'done' is excluded. Order: group, then newest first.
    assert_eq!(keys(&r), ["rev", "team", "men", "asg", "aut", "unk", "sub", "rel"]);
    let groups: Vec<_> = r.iter().map(|x| x.group).collect();
    use QueueGroup::*;
    assert_eq!(
        groups,
        [ReviewRequested, Mentioned, Mentioned, Assigned, YourPrs, Other, Other, Other]
    );
    let rev = &r[0];
    assert_eq!(rev.issue_id, Some(3));
    assert_eq!(rev.repo, "o/b");
    assert_eq!(rev.number, Some(1));
    assert!(rev.is_pr);
    assert_eq!(rev.state, Some(IssueState::Open));
    assert_eq!(rev.author.as_deref(), Some("bob"));
    assert_eq!(rev.checks, Some(CheckState::Failure));
    assert!(rev.unread);
    assert!(!r[1].unread);
    // Plain issue: no checks, not a PR.
    let men = &r[2];
    assert!(!men.is_pr && men.checks.is_none());
    assert_eq!(men.author.as_deref(), Some("me"));
    // PR without author or check state.
    let aut = &r[4];
    assert!(aut.author.is_none() && aut.checks.is_none());
}

#[test]
fn flat_inbox_is_newest_first() {
    let (_d, db) = fresh();
    seed(&db);
    seed_inbox(&db);
    let r = rows(&db, QueueQuery { flat: true, ..q(QueueKind::Inbox, None) });
    assert_eq!(keys(&r), ["unk", "sub", "team", "men", "asg", "aut", "rev", "rel"]);
    // The rows keep their group; only the order changes.
    assert_eq!(r[0].group, QueueGroup::Other);
}

#[test]
fn inbox_row_without_issue() {
    let (_d, db) = fresh();
    seed(&db);
    seed_inbox(&db);
    let r = rows(&db, q(QueueKind::Inbox, None));
    let rel = r.iter().find(|x| x.key == "rel").unwrap();
    assert!(rel.issue_id.is_none() && rel.number.is_none());
    assert!(rel.state.is_none() && rel.author.is_none() && rel.checks.is_none());
    assert!(!rel.is_pr);
    assert_eq!(rel.title, "t");

    // An item that is not in the cache still has its number, and its page.
    db.write(|c| c.execute_batch("UPDATE notifications SET issue_id = NULL, subject_number = 77 WHERE id = 'aut'")).unwrap();
    let r = rows(&db, q(QueueKind::Inbox, None));
    let aut = r.iter().find(|x| x.key == "aut").unwrap();
    assert_eq!((aut.issue_id, aut.number, aut.is_pr), (None, Some(77), true));
}

#[test]
fn inbox_repo_filter() {
    let (_d, db) = fresh();
    seed(&db);
    seed_inbox(&db);
    let r = rows(&db, q(QueueKind::Inbox, Some(2)));
    assert_eq!(keys(&r), ["rev", "team", "aut", "rel"]);
    assert!(r.iter().all(|x| x.repo_id == 2));
}

#[test]
fn pulls_and_issues() {
    let (_d, db) = fresh();
    seed(&db);
    let pulls = rows(&db, q(QueueKind::Pulls, None));
    assert_eq!(keys(&pulls), ["6", "3", "2"]);
    assert!(pulls.iter().all(|r| r.is_pr && r.group == QueueGroup::Open));
    assert_eq!(pulls[0].checks, None);
    assert_eq!(pulls[1].checks, Some(CheckState::Failure));
    assert_eq!(pulls[2].checks, Some(CheckState::Success));
    // p3 was viewed at its update time; p6 at 0 is stale; p2 never viewed.
    assert_eq!(pulls.iter().map(|r| r.unread).collect::<Vec<_>>(), [true, false, true]);
    assert_eq!(pulls[0].author, None);
    assert_eq!(pulls[2].author.as_deref(), Some("bob"));
    assert_eq!(pulls[2].number, Some(2));
    assert_eq!(pulls[2].issue_id, Some(2));

    let issues = rows(&db, q(QueueKind::Issues, None));
    assert_eq!(keys(&issues), ["1"]);
    assert!(!issues[0].is_pr && issues[0].checks.is_none());

    assert_eq!(keys(&rows(&db, q(QueueKind::Pulls, Some(1)))), ["2"]);
    assert!(rows(&db, q(QueueKind::Issues, Some(2))).is_empty());
}

#[test]
fn reviews_only_requested_from_viewer() {
    let (_d, db) = fresh();
    seed(&db);
    let r = rows(&db, q(QueueKind::Reviews, None));
    // p5 is merged, p2 is requested from bob.
    assert_eq!(keys(&r), ["6", "3"]);
    assert!(r.iter().all(|x| x.group == QueueGroup::ReviewRequested));
    assert_eq!(keys(&rows(&db, q(QueueKind::Reviews, Some(1)))), Vec::<&str>::new());
}

#[test]
fn unpinned_repos_show_only_search_hits() {
    let (_d, db) = fresh();
    seed(&db);
    db.write(|c| {
        c.execute_batch(
            "INSERT INTO repos(id, node_id, owner, name, updated_at) VALUES (3,'R','x','y',0);
             INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,created_at,updated_at) VALUES
               (7,'I',3,1,1,'open','p7',0,70), (8,'I',3,2,0,'open','i8',0,80), (9,'I',3,3,1,'open','p9',0,90);
             INSERT INTO search_hits VALUES ('review_requested', 7), ('assigned', 8);",
        )
    })
    .unwrap();
    // p9 is cached but neither pinned nor a hit.
    assert_eq!(keys(&rows(&db, q(QueueKind::Pulls, None))), ["7", "6", "3", "2"]);
    assert_eq!(keys(&rows(&db, q(QueueKind::Issues, None))), ["8", "1"]);
    assert_eq!(keys(&rows(&db, q(QueueKind::Reviews, None))), ["7", "6", "3"]);
}

#[test]
fn counts_match_rows() {
    let (_d, db) = fresh();
    seed(&db);
    seed_inbox(&db);
    use QueueGroup::*;
    let counts = |query| db.read(|c| queries::queue::counts(c, &query, None)).unwrap();
    assert_eq!(
        counts(q(QueueKind::Inbox, None)),
        [(ReviewRequested, 1), (Mentioned, 2), (Assigned, 1), (YourPrs, 1), (Other, 3)]
    );
    assert_eq!(counts(q(QueueKind::Inbox, Some(2))), [(ReviewRequested, 1), (Mentioned, 1), (YourPrs, 1), (Other, 1)]);
    assert_eq!(counts(q(QueueKind::Pulls, None)), [(Open, 3)]);
    assert_eq!(counts(q(QueueKind::Issues, None)), [(Open, 1)]);
    assert_eq!(counts(q(QueueKind::Reviews, None)), [(ReviewRequested, 2)]);
    assert!(counts(q(QueueKind::Issues, Some(2))).is_empty());
    assert!(counts(q(QueueKind::Reviews, Some(1))).is_empty());
    for kind in [QueueKind::Inbox, QueueKind::Pulls, QueueKind::Issues, QueueKind::Reviews] {
        for repo in [None, Some(1), Some(2)] {
            let query = q(kind, repo);
            let total: u32 = counts(query).iter().map(|c| c.1).sum();
            assert_eq!(total as usize, rows(&db, query).len(), "{query:?}");
        }
    }
    let empty = fresh();
    assert!(empty.1.read(|c| queries::queue::counts(c, &q(QueueKind::Inbox, None), None)).unwrap().is_empty());
}

#[test]
fn paging() {
    let (_d, db) = fresh();
    seed(&db);
    let query = q(QueueKind::Pulls, None);
    let page = |offset| {
        db.read(|c| queries::queue::page(c, &query, None, PageReq { offset, limit: 2 })).unwrap()
    };
    let first = page(0);
    assert_eq!(keys(&first.items), ["6", "3"]);
    assert_eq!(first.next, Some(2));
    let second = page(2);
    assert_eq!(keys(&second.items), ["2"]);
    assert_eq!(second.next, None);
}

fn inbox_keys(db: &Db) -> Vec<String> {
    rows(db, q(QueueKind::Inbox, None)).into_iter().map(|r| r.key).collect()
}

fn unread(db: &Db) -> u32 {
    db.read(queries::inbox::unread_count).unwrap()
}

#[test]
fn done_hides_and_returns_on_later_update() {
    let (_d, db) = fresh();
    seed(&db);
    seed_inbox(&db);
    let before = unread(&db);
    assert!(db.write(|c| queries::inbox::set_done(c, "sub", 1000)).unwrap());
    assert!(!inbox_keys(&db).contains(&"sub".to_string()));
    assert_eq!(unread(&db), before - 1);
    let page = db
        .read(|c| queries::inbox::list(c, &fl_types::InboxFilter::default(), PageReq { offset: 0, limit: 100 }))
        .unwrap();
    assert!(page.items.iter().all(|r| r.id != "sub"));
    // done_at = MAX(now, updated_at): a future-dated row is hidden too.
    assert!(db.write(|c| queries::inbox::set_done(c, "unk", 5)).unwrap());
    assert!(!inbox_keys(&db).contains(&"unk".to_string()));
    // A later update brings it back.
    db.write(|c| c.execute("UPDATE notifications SET updated_at = 1001 WHERE id = 'sub'", []))
        .unwrap();
    assert!(inbox_keys(&db).contains(&"sub".to_string()));
    assert!(!db.write(|c| queries::inbox::set_done(c, "missing", 1)).unwrap());
}

#[test]
fn snooze_hides_until_time_passes() {
    let (_d, db) = fresh();
    seed(&db);
    seed_inbox(&db);
    let before = unread(&db);
    assert!(db.write(|c| queries::inbox::snooze(c, "men", 4_000_000_000)).unwrap());
    assert!(!inbox_keys(&db).contains(&"men".to_string()));
    assert_eq!(unread(&db), before - 1);
    assert!(db.write(|c| queries::inbox::snooze(c, "men", 1)).unwrap());
    assert!(inbox_keys(&db).contains(&"men".to_string()));
    assert_eq!(unread(&db), before);
    // Done clears a snooze.
    db.write(|c| queries::inbox::snooze(c, "asg", 4_000_000_000)).unwrap();
    db.write(|c| queries::inbox::set_done(c, "asg", 1)).unwrap();
    let until: Option<i64> = db
        .read(|c| c.query_row("SELECT snoozed_until FROM notifications WHERE id = 'asg'", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(until, None);
}

#[test]
fn the_viewers_own_comments_and_commits_are_not_new() {
    let (_d, db) = fresh();
    seed(&db);
    // p6 was last viewed at 0 and updated at 60.
    let reason = |db: &Db| {
        rows(db, q(QueueKind::Pulls, None)).into_iter().find(|r| r.issue_id == Some(6)).unwrap().reason
    };
    db.write(|c| {
        c.execute_batch(
            "INSERT INTO comments(id, issue_id, author_id, created_at, updated_at) VALUES (1, 6, 1, 50, 50);
             INSERT INTO commits(repo_id, oid, headline, author_login, authored_at) VALUES (2, 'a', 'mine', 'me', 50);
             INSERT INTO pr_commits(pr_id, oid, position) VALUES (6, 'a', 0);",
        )
    })
    .unwrap();
    assert_eq!(reason(&db), None);

    db.write(|c| {
        c.execute_batch(
            "INSERT INTO commits(repo_id, oid, headline, author_login, authored_at) VALUES (2, 'b', 'theirs', 'bob', 55);
             INSERT INTO pr_commits(pr_id, oid, position) VALUES (6, 'b', 1);",
        )
    })
    .unwrap();
    assert_eq!(reason(&db), Some(RowReason::NewCommits));

    // A comment without a cached author still counts.
    db.write(|c| c.execute_batch("INSERT INTO comments(id, issue_id, author_id, created_at, updated_at) VALUES (2, 6, 2, 55, 55), (3, 6, NULL, 56, 56);")).unwrap();
    assert_eq!(reason(&db), Some(RowReason::NewComments(2)));
}

/// Bot PRs on the viewer's repo 1 (`o` is a member org), one per rule
/// that keeps a PR out of the batch; repo 2 is someone else's.
fn seed_bots(db: &Db) {
    db.write(|c| {
        c.execute_batch(
            "INSERT INTO settings VALUES ('viewer', '{\"id\":1,\"login\":\"me\"}');
             INSERT INTO users(id, login, avatar_url) VALUES
               (1, 'me', 'https://avatars.githubusercontent.com/u/1'),
               (2, 'bob', 'https://avatars.githubusercontent.com/u/2'),
               (3, 'dependabot', 'https://avatars.githubusercontent.com/in/29110');
             INSERT INTO repos(id, node_id, owner, name, updated_at, pinned, member) VALUES
               (1,'R','o','a',0,1,1), (2,'R','x','b',0,1,0);
             INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,author_id,created_at,updated_at) VALUES
               (1,'I',1,1,1,'open','green',3,0,10),
               (2,'I',1,2,1,'open','draft',3,0,10),
               (3,'I',1,3,1,'open','pending',3,0,10),
               (4,'I',1,4,1,'open','failed',3,0,10),
               (5,'I',1,5,1,'open','no checks',3,0,10),
               (6,'I',1,6,1,'open','conflict',3,0,10),
               (7,'I',1,7,1,'open','unknown',3,0,10),
               (8,'I',1,8,1,'open','changes',3,0,10),
               (9,'I',1,9,1,'open','waiting',3,0,10),
               (10,'I',1,10,1,'open','human',2,0,10),
               (11,'I',2,1,1,'open','not my repo',3,0,10),
               (12,'I',1,11,1,'open','green too',3,0,10);
             INSERT INTO pr_details(issue_id,base_ref,head_ref,base_oid,head_oid,is_draft,check_state,mergeable,review_decision) VALUES
               (1,'m','h','b','h',0,'SUCCESS','MERGEABLE',NULL),
               (2,'m','h','b','h',1,'SUCCESS','MERGEABLE',NULL),
               (3,'m','h','b','h',0,'PENDING','MERGEABLE',NULL),
               (4,'m','h','b','h',0,'FAILURE','MERGEABLE',NULL),
               (5,'m','h','b','h',0,NULL,'MERGEABLE',NULL),
               (6,'m','h','b','h',0,'SUCCESS','CONFLICTING',NULL),
               (7,'m','h','b','h',0,'SUCCESS','UNKNOWN',NULL),
               (8,'m','h','b','h',0,'SUCCESS','MERGEABLE','CHANGES_REQUESTED'),
               (9,'m','h','b','h',0,'SUCCESS','MERGEABLE',NULL),
               (10,'m','h','b','h',0,'SUCCESS','MERGEABLE',NULL),
               (11,'m','h','b','h',0,'SUCCESS','MERGEABLE',NULL),
               (12,'m','h','b','h',0,'SUCCESS','MERGEABLE','APPROVED');
             INSERT INTO action_queue(id, kind, payload_json, target_table, target_id, next_attempt_at, created_at)
               VALUES (1, 'label', '{}', 'issues', 9, 0, 0);
             INSERT INTO pending_fields VALUES ('issues', 9, 'labels', 1, NULL);
             INSERT INTO pr_review_requests VALUES (11, 'me'), (2, 'me');",
        )
    })
    .unwrap();
}

#[test]
fn merge_batch_keeps_only_green_bot_prs_on_my_repos() {
    let (_d, db) = fresh();
    seed_bots(&db);
    let home = q(QueueKind::Home, None);
    let ids = db.read(|c| queries::queue::merge_candidates(c, &home, None)).unwrap();
    // The human PR and the bot PR on someone else's repo (in the group by its
    // review request) are not candidates; the draft is in the group by its
    // review request, so it shows as a blocked row.
    assert_eq!(ids, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 12]);
    let batch = db.read(|c| queries::queue::merge_batch(c, &ids)).unwrap();
    let blockers: Vec<(i64, Option<&str>)> = batch.iter().map(|p| (p.issue_id, p.blocker.as_deref())).collect();
    assert_eq!(
        blockers,
        vec![
            (1, None),
            (2, Some("Draft")),
            (3, Some("Checks pending")),
            (4, Some("Checks failed")),
            (5, Some("No checks")),
            (6, Some("Has conflicts")),
            (7, Some("Mergeability unknown")),
            (8, Some("Changes requested")),
            (9, Some("A change is waiting to sync")),
            (12, None),
        ]
    );
    assert_eq!(batch[0].repo, "o/a");
    assert_eq!(batch[0].author.as_deref(), Some("dependabot"));

    // A PR merged since the list was read is named as such.
    db.write(|c| c.execute_batch("UPDATE issues SET state = 'merged' WHERE id = 1")).unwrap();
    let batch = db.read(|c| queries::queue::merge_batch(c, &[1])).unwrap();
    assert_eq!(batch[0].blocker.as_deref(), Some("Merged"));
}

#[test]
fn batch_method_is_the_most_common_last_method() {
    let (_d, db) = fresh();
    seed_bots(&db);
    let method = |repos: &[i64]| db.read(|c| queries::queue::batch_method(c, repos)).unwrap();
    assert_eq!(method(&[1, 2]), fl_types::MergeMethod::Merge);
    db.write(|c| {
        c.execute_batch("INSERT INTO repo_merge_methods VALUES (1, 'squash'), (2, 'squash');")
    })
    .unwrap();
    assert_eq!(method(&[1, 2]), fl_types::MergeMethod::Squash);
}
