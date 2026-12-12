//! Icons: our own drawings (`DESIGN.md`, "Icons"), in place of gpui-kit's
//! Lucide set. `assets/icons` holds them under the Lucide file names, so every
//! `IconName` keeps working. The kit's Lucide icons stay as the fallback for
//! paths we did not draw.
//! To add an icon: draw it in `assets/icons/draw.py`, run that, and add the name
//! to `svgs!` below.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

macro_rules! svgs {
    ($dir:literal: $($name:literal),* $(,)?) => {
        &[$((concat!($dir, "/", $name, ".svg"), include_bytes!(concat!("../assets/", $dir, "/", $name, ".svg")))),*]
    };
}

/// (asset path, SVG bytes).
static ICONS: &[(&str, &[u8])] = svgs!("icons":
    "arrow-down", "arrow-left", "arrow-right", "arrow-up", "bell", "book-marked", "book-open", "calendar",
    "check", "chevron-down", "chevron-left", "chevron-right", "chevron-up", "chevrons-up-down", "circle-alert",
    "circle-check", "circle-dot", "circle-user", "circle-x", "clock", "close", "columns-2", "compass", "copy",
    "dash", "ellipsis-vertical", "ellipsis", "external-link", "eye-off", "eye", "file-text", "file",
    "folder-closed", "folder-open", "folder", "git-commit-horizontal", "git-fork", "git-merge",
    "git-pull-request-closed", "git-pull-request-draft", "git-pull-request", "globe", "house", "inbox", "info",
    "loader-circle", "loader", "menu", "minus", "moon", "palette", "panel-left-close", "panel-left-open",
    "panel-left", "pin", "plus", "refresh-cw", "search", "settings-2", "settings", "star-fill", "star-off",
    "star", "sun", "triangle-alert", "user", "x",
);

/// The navigation icons as two one-colour layers (`icons::nav`).
static NAV: &[(&str, &[u8])] = svgs!("nav":
    "home-stem", "home-branch", "inbox-stem", "inbox-branch", "pulls-stem", "pulls-branch", "issues-stem",
    "issues-branch", "reviews-stem", "reviews-branch", "repos-stem", "repos-branch", "starred-stem",
    "starred-branch", "explore-stem", "explore-branch", "search-stem", "search-branch",
);

/// The "Commit graph" state marks (`icons::ListIcons::Graph`).
static GRAPH: &[(&str, &[u8])] =
    svgs!("graph": "pr-open", "pr-draft", "pr-merged", "pr-closed", "issue-open", "issue-closed");

// Lucide icons outside the kit's default bundle. `ICONS` serves each of them
// first (see the test); they stay so a missing file still draws.
gpui_kit::assets::icon_assets!(
    pub ExtraIcons,
    [GitPullRequest, CircleDot, Compass, House, BookMarked, Columns2, GitFork, GitCommitHorizontal, Pin, GitMerge, GitPullRequestClosed, Clock, X, PanelLeftClose, PanelLeftOpen]
);

/// The logo as two one-colour layers (`titlebar.rs`), from
/// `docs/design/logo/a-branch-f.svg`.
static LOGO: &[(&str, &[u8])] = &[
    ("logo/stem.svg", include_bytes!("../assets/logo/stem.svg")),
    ("logo/branch.svg", include_bytes!("../assets/logo/branch.svg")),
];

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = ICONS.iter().chain(NAV).chain(GRAPH).chain(LOGO).find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.extend(ICONS.iter().chain(NAV).chain(GRAPH).map(|(p, _)| *p).filter(|p| p.starts_with(path)).map(SharedString::from));
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::AssetSource as _;

    use super::{AppAssets, ExtraIcons, ICONS};

    #[test]
    fn every_extra_icon_has_a_file_of_its_own() {
        for path in ExtraIcons.list("icons/").unwrap() {
            assert!(ICONS.iter().any(|(p, _)| *p == path.as_ref()), "{path} has no file");
        }
    }

    #[test]
    fn our_drawings_win_over_the_kit_icons() {
        for (path, _) in ICONS {
            let bytes = AppAssets.load(path).unwrap().unwrap();
            assert!(String::from_utf8_lossy(&bytes).contains("viewBox=\"2 2 16 16\""), "{path} is not our drawing");
        }
    }
}
