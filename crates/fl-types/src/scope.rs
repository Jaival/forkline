//! What a data change touched.

use std::ops::BitOr;

/// A set of kinds of local data. Join them with `|`; the default is empty.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Scope(u8);

impl Scope {
    /// Issues and the fields they share with pull requests.
    pub const ISSUES: Self = Self(1 << 0);
    /// Pull request details: checks, reviews, threads.
    pub const PR: Self = Self(1 << 1);
    /// Notifications.
    pub const INBOX: Self = Self(1 << 2);
    /// Repositories, pins, stars and the Explore feed.
    pub const REPOS: Self = Self(1 << 3);
    /// Search results.
    pub const SEARCH: Self = Self(1 << 4);
    /// Sync status, sign-in state and the action queue.
    pub const SYNC: Self = Self(1 << 5);
    /// Saved views.
    pub const VIEWS: Self = Self(1 << 6);
    /// User settings.
    pub const SETTINGS: Self = Self(1 << 7);

    /// Both sets, for constants (else use `|`).
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether the two sets share a scope.
    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

impl BitOr for Scope {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        self.with(other)
    }
}

/// Emitted when sync or an action changed rows. Views that show one of
/// `scopes` read again.
#[derive(Debug, Clone, Copy)]
pub struct DataChanged {
    pub scopes: Scope,
}

#[cfg(test)]
mod tests {
    use super::Scope;

    #[test]
    fn scopes_join_and_intersect() {
        let all = [
            Scope::ISSUES,
            Scope::PR,
            Scope::INBOX,
            Scope::REPOS,
            Scope::SEARCH,
            Scope::SYNC,
            Scope::VIEWS,
            Scope::SETTINGS,
        ];
        for (i, a) in all.iter().enumerate() {
            for (j, b) in all.iter().enumerate() {
                assert_eq!(a.intersects(*b), i == j, "{a:?} {b:?}");
            }
            assert!(!a.intersects(Scope::default()));
        }
        assert!((Scope::ISSUES | Scope::PR).intersects(Scope::PR | Scope::INBOX));
        assert!(!(Scope::ISSUES | Scope::PR).intersects(Scope::INBOX | Scope::SYNC));
    }
}
