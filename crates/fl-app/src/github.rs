//! Links to github.com.

/// The page of `repo` (`owner/name`), or of its issue or pull request `number`.
pub fn github_url(repo: &str, number: Option<i64>, is_pr: bool) -> String {
    match number {
        None => format!("https://github.com/{repo}"),
        Some(n) if is_pr => format!("https://github.com/{repo}/pull/{n}"),
        Some(n) => format!("https://github.com/{repo}/issues/{n}"),
    }
}

#[cfg(test)]
mod tests {
    use super::github_url;

    #[test]
    fn links_a_repo_a_pull_request_and_an_issue() {
        assert_eq!(github_url("o/a", None, false), "https://github.com/o/a");
        assert_eq!(github_url("o/a", Some(7), true), "https://github.com/o/a/pull/7");
        assert_eq!(github_url("o/a", Some(7), false), "https://github.com/o/a/issues/7");
    }
}
