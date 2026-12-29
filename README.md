# Forkline

Forkline is a local-first GitHub client for Windows 11. It syncs GitHub data
into SQLite and reads from that local cache. The UI is GPUI (Zed's UI
framework) with gpui-component, in the same Rust process as the backend.

Closing the window hides it: Forkline stays in the system tray and goes on
syncing. Click its icon there to show the window; right-click it to quit.

## Development

Requirements: Rust and Git for Windows on PATH (used for diffs).

```powershell
cargo run -p fl-app --release
```

The default database lives under `%LOCALAPPDATA%\Forkline`. Use a separate
directory for generated data:

```powershell
cargo run -p fl-fake --release -- --data-dir fake-data
cargo run -p fl-app --release -- --offline --data-dir fake-data
```

Generated databases and `fake-data/` are ignored by Git. `--offline` starts
the app without the sync engine.

Checks:

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Bench (release, fake data):

```powershell
cargo build --release -p fl-app -p fl-bench
target/release/fl-bench gpui
```

## Installer

GitHub builds it for a release (see below). To build it by hand:

Requirements: [Inno Setup](https://jrsoftware.org/isinfo.php) 6.6 or later and
[cargo-about](https://github.com/EmbarkStudios/cargo-about) 0.9.3. The
client ID of the GitHub OAuth app goes into the build; without it, sign-in
works only with a token.

```powershell
$env:FORKLINE_GITHUB_CLIENT_ID = "<client id>"
cargo build --release -p fl-app
cargo about generate --locked --fail -m crates/fl-app/Cargo.toml -o target/THIRD-PARTY-LICENSES.txt installer/third-party.hbs
& "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" installer\forkline.iss
```

The result is `target\installer\forkline-<version>-setup.exe`, with the version
from `Cargo.toml`. It installs for the current user, without administrator
rights, and updates an older version. The data in `%LOCALAPPDATA%\Forkline`
stays, also when Forkline is uninstalled. The installer is not signed, so
Windows SmartScreen warns when it was downloaded.

## Release

`.github/workflows/release.yml` builds the installer, installs it, starts the
app once and puts it on a draft release.

1. Set `version` in `Cargo.toml`, run `cargo update --workspace`, and merge it
   to `main`.
2. Wait until CI on `main` has passed.
3. Push the tag: `git tag v0.2.1 origin/main`, then `git push origin v0.2.1`.
4. Read the draft on GitHub, try its installer and publish it.

The repository variable `FORKLINE_GITHUB_CLIENT_ID` holds the client ID of the
GitHub OAuth app; without it the release stops. "Run workflow" on the Actions
page builds and tests the installer without a release.

## Licence

MIT, see `LICENSE`. `vendor/gpui-pre-windows` is Apache-2.0, the fonts are under
the SIL Open Font License (`crates/fl-app/fonts/<id>/OFL.txt`).

## Sign-in

Sign in from the bottom of the sidebar, or set `FORKLINE_GITHUB_TOKEN` in dev.
See `docs/HANDOFF.md` for the current state.
