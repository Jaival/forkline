//! GraphQL queries for full issue / PR nodes, and paging of the connections
//! inside one node.

use serde_json::{Value, json};

use crate::Result;
use crate::github::Github;

macro_rules! actor {
    () => {
        "fragment A on Actor{login avatarUrl ... on User{databaseId name} ... on Bot{databaseId}}"
    };
}
macro_rules! back {
    () => {
        "pageInfo{hasPreviousPage startCursor}"
    };
}
macro_rules! fwd {
    () => {
        "pageInfo{hasNextPage endCursor}"
    };
}
// Node selections and page arguments, shared by the first query and the
// follow-up page queries so the two cannot drift apart.
macro_rules! comment_sel {
    () => {
        "databaseId body bodyHTML createdAt updatedAt author{...A}"
    };
}
// Issue timelines have no merge events: GitHub rejects MERGED_EVENT and a
// MergedEvent fragment on an Issue.
macro_rules! timeline_args {
    (issue) => {
        "first:100,itemTypes:[LABELED_EVENT,UNLABELED_EVENT,ASSIGNED_EVENT,UNASSIGNED_EVENT,CLOSED_EVENT,REOPENED_EVENT,CROSS_REFERENCED_EVENT,RENAMED_TITLE_EVENT]"
    };
    (pr) => {
        "first:100,itemTypes:[LABELED_EVENT,UNLABELED_EVENT,ASSIGNED_EVENT,UNASSIGNED_EVENT,CLOSED_EVENT,REOPENED_EVENT,CROSS_REFERENCED_EVENT,RENAMED_TITLE_EVENT,MERGED_EVENT]"
    };
}
macro_rules! timeline_sel {
    (pr) => {
        concat!(timeline_sel!(issue), " ... on MergedEvent{createdAt actor{...A}}")
    };
    (issue) => {
        "__typename
         ... on LabeledEvent{createdAt actor{...A} label{name}}
         ... on UnlabeledEvent{createdAt actor{...A} label{name}}
         ... on AssignedEvent{createdAt actor{...A} assignee{... on User{login} ... on Bot{login}}}
         ... on UnassignedEvent{createdAt actor{...A} assignee{... on User{login} ... on Bot{login}}}
         ... on ClosedEvent{createdAt actor{...A}}
         ... on ReopenedEvent{createdAt actor{...A}}
         ... on CrossReferencedEvent{createdAt actor{...A}
           source{... on Issue{number repository{nameWithOwner}} ... on PullRequest{number repository{nameWithOwner}}}}
         ... on RenamedTitleEvent{createdAt actor{...A} previousTitle currentTitle}"
    };
}
macro_rules! review_sel {
    () => {
        "databaseId state body bodyHTML submittedAt author{...A}"
    };
}
macro_rules! thread_comment_sel {
    () => {
        "databaseId body bodyHTML createdAt author{...A} commit{oid} pullRequestReview{databaseId}"
    };
}
macro_rules! thread_sel {
    () => {
        concat!(
            "id isResolved isOutdated path diffSide line startLine originalLine
             comments(first:50){",
            fwd!(),
            " nodes{",
            thread_comment_sel!(),
            "}}"
        )
    };
}
macro_rules! commit_sel {
    () => {
        "commit{oid messageHeadline authoredDate author{user{login}} statusCheckRollup{state}}"
    };
}
macro_rules! check_sel {
    () => {
        "... on CheckRun{databaseId name status conclusion detailsUrl startedAt completedAt}"
    };
}
macro_rules! common {
    ($k:ident) => {
        concat!(
            "id databaseId number title body bodyHTML state createdAt updatedAt closedAt author{...A} milestone{title}
             labels(first:50){nodes{name color}} assignees(first:20){nodes{databaseId login avatarUrl name}}
             comments(last:100){totalCount ",
            back!(),
            " nodes{",
            comment_sel!(),
            "}}
             timelineItems(",
            timeline_args!($k),
            "){",
            fwd!(),
            " nodes{",
            timeline_sel!($k),
            "}}"
        )
    };
}

macro_rules! pr_sel {
    () => {
        concat!(
        " isDraft mergeable mergeStateStatus reviewDecision baseRefName headRefName baseRefOid headRefOid
          additions deletions changedFiles
          reviewRequests(first:20){nodes{requestedReviewer{... on User{login} ... on Team{combinedSlug}}}}
          closingIssuesReferences(first:10){nodes{databaseId}}
          reviews(last:50){",
        back!(),
        " nodes{",
        review_sel!(),
        "}}
          reviewThreads(first:50){totalCount ",
        fwd!(),
        " nodes{",
        thread_sel!(),
        "}}
          commits(last:100){",
        back!(),
        " nodes{",
        commit_sel!(),
        "}}
          head:commits(last:1){nodes{commit{id oid statusCheckRollup{state contexts(first:50){",
        fwd!(),
        " nodes{",
        check_sel!(),
        "}}}}}}",
        )
    };
}

pub const ISSUES_QUERY: &str = concat!(
    "query($owner:String!,$name:String!,$after:String,$since:DateTime){repository(owner:$owner,name:$name){",
    "issues(first:50,after:$after,orderBy:{field:UPDATED_AT,direction:DESC},filterBy:{since:$since})",
    "{pageInfo{hasNextPage endCursor} nodes{",
    common!(issue),
    "}}}}",
    actor!()
);

pub const PULLS_QUERY: &str = concat!(
    "query($owner:String!,$name:String!,$after:String){repository(owner:$owner,name:$name){",
    "pullRequests(first:10,after:$after,orderBy:{field:UPDATED_AT,direction:DESC})",
    "{pageInfo{hasNextPage endCursor} nodes{",
    common!(pr),
    pr_sel!(),
    "}}}}",
    actor!()
);

macro_rules! repo_sel {
    () => {
        "repository{databaseId id name owner{login} description primaryLanguage{name} defaultBranchRef{name}
          licenseInfo{spdxId} isPrivate isFork stargazerCount forkCount pushedAt updatedAt}"
    };
}

/// Full issue / PR nodes by node id, with their repository.
pub const NODES_QUERY: &str = concat!(
    "query($ids:[ID!]!){nodes(ids:$ids){__typename ... on Issue{",
    repo_sel!(),
    " ",
    common!(issue),
    "} ... on PullRequest{",
    repo_sel!(),
    " ",
    common!(pr),
    pr_sel!(),
    "}}}",
    actor!()
);

// ---- per-item connection paging ---------------------------------------------

/// Extra pages fetched per connection and item. Guards the rate limit: a
/// connection longer than `100 * (1 + MAX_EXTRA_PAGES)` nodes stays partial.
pub const MAX_EXTRA_PAGES: usize = 10;

/// One paged connection of an item, re-queried through `node(id:)`.
struct Conn {
    /// GraphQL types that own the connection.
    on: &'static [&'static str],
    /// Field between the node and the connection (`statusCheckRollup`).
    parent: Option<&'static str>,
    field: &'static str,
    /// Connection arguments of the first query, without the cursor.
    args: &'static str,
    select: &'static str,
    /// `last:` connections page towards older nodes.
    backward: bool,
}

const COMMENTS: Conn = Conn { on: &["Issue", "PullRequest"], parent: None, field: "comments", args: "last:100", select: comment_sel!(), backward: true };
const ISSUE_TIMELINE: Conn = Conn { on: &["Issue"], parent: None, field: "timelineItems", args: timeline_args!(issue), select: timeline_sel!(issue), backward: false };
const PR_TIMELINE: Conn = Conn { on: &["PullRequest"], parent: None, field: "timelineItems", args: timeline_args!(pr), select: timeline_sel!(pr), backward: false };
const REVIEWS: Conn = Conn { on: &["PullRequest"], parent: None, field: "reviews", args: "last:50", select: review_sel!(), backward: true };
const COMMITS: Conn = Conn { on: &["PullRequest"], parent: None, field: "commits", args: "last:100", select: commit_sel!(), backward: true };
const THREADS: Conn = Conn { on: &["PullRequest"], parent: None, field: "reviewThreads", args: "first:50", select: thread_sel!(), backward: false };
const THREAD_COMMENTS: Conn =
    Conn { on: &["PullRequestReviewThread"], parent: None, field: "comments", args: "first:50", select: thread_comment_sel!(), backward: false };
const CHECKS: Conn = Conn { on: &["Commit"], parent: Some("statusCheckRollup"), field: "contexts", args: "first:50", select: check_sel!(), backward: false };

/// Fetch the remaining pages of `conn` (a connection object holding `pageInfo`
/// and `nodes`) for node `id`, up to `MAX_EXTRA_PAGES`.
async fn fill(gh: &Github, token: &str, id: &str, c: &Conn, conn: &mut Value) -> Result<()> {
    let page_info = if c.backward { back!() } else { fwd!() };
    let cursor_arg = if c.backward { "before" } else { "after" };
    let mut inner = format!("{}({},{cursor_arg}:$after){{{page_info} nodes{{{}}}}}", c.field, c.args, c.select);
    if let Some(p) = c.parent {
        inner = format!("{p}{{{inner}}}");
    }
    let on: String = c.on.iter().map(|t| format!("... on {t}{{{inner}}} ")).collect();
    let fragment = if c.select.contains("...A") { actor!() } else { "" };
    let query = format!("query($id:ID!,$after:String){{node(id:$id){{{on}}}}}{fragment}");
    let path: Vec<&str> = ["node"].into_iter().chain(c.parent).chain([c.field]).collect();
    let mut pages = gh.graphql_pages(token, &query, json!({ "id": id }), &path, MAX_EXTRA_PAGES);
    pages.resume(&conn["pageInfo"]);
    while let Some(new) = pages.next().await? {
        let Some(old) = conn["nodes"].as_array_mut() else { break };
        if c.backward {
            old.splice(0..0, new);
        } else {
            old.extend(new);
        }
    }
    Ok(())
}

/// Page every capped connection of one issue / PR node to completion (or the cap).
pub(super) async fn complete(gh: &Github, token: &str, n: &mut Value, is_pr: bool) -> Result<()> {
    let id = n["id"].as_str().unwrap_or_default().to_owned();
    fill(gh, token, &id, &COMMENTS, &mut n["comments"]).await?;
    fill(gh, token, &id, if is_pr { &PR_TIMELINE } else { &ISSUE_TIMELINE }, &mut n["timelineItems"]).await?;
    if !is_pr {
        return Ok(());
    }
    fill(gh, token, &id, &REVIEWS, &mut n["reviews"]).await?;
    fill(gh, token, &id, &COMMITS, &mut n["commits"]).await?;
    fill(gh, token, &id, &THREADS, &mut n["reviewThreads"]).await?;
    for t in n["reviewThreads"]["nodes"].as_array_mut().into_iter().flatten() {
        let tid = t["id"].as_str().unwrap_or_default().to_owned();
        fill(gh, token, &tid, &THREAD_COMMENTS, &mut t["comments"]).await?;
    }
    let head = &mut n["head"]["nodes"][0]["commit"];
    let oid = head["id"].as_str().unwrap_or_default().to_owned();
    fill(gh, token, &oid, &CHECKS, &mut head["statusCheckRollup"]["contexts"]).await?;
    Ok(())
}
