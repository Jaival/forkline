# Release plan: installers for Windows, macOS and Linux

Date: 2026-12-29. Status: planned, nothing built. The model is tidemail's
`.github/workflows/release.yml` (tidemail PR 46).

## Decisions

| | Decision |
| --- | --- |
| R1 | The first release made by the pipeline is 0.2.1, for Windows. macOS and Linux join in a later version, when steps 2-6 are done. |
| R2 | A tag `v<version>` starts the release. It creates a draft; the user publishes it by hand. |
| R3 | Windows and macOS are not signed for now. Sign macOS (paid Apple Developer account) before offering it widely. |
| R4 | macOS is for Apple silicon only, until someone asks for Intel. |
| R5 | macOS and Linux are marked "beta" until they are tested by hand on real machines. |
| R6 | No updates inside the app for now. Users download the new version. |
| R7 | No tray icon on macOS and Linux in the first version: closing the window quits, as `on_close` already does without `InTray`. |
| R8 | Licence: MIT (`LICENSE`). The vendored `gpui-pre-windows` stays under Apache-2.0, the fonts under the OFL. |

## Before step 1

- Merge the open stack (`docs/HANDOFF.md`, "Merge order"), then
  `send-text-once` (#85) and `html-paragraph-text`. `installer/forkline.iss` is
  only in the stack.

## Steps, one pull request each

### 1. Windows release

`release.yml`, as in tidemail:

- Triggers: a tag `v*`; a manual run; a pull request that changes `installer/**`
  or the workflow. The last two only build and test the installer.
- Check that the tag matches `version` in `Cargo.toml` and is on `main`.
- Build with `--release --locked`, then the installer with Inno Setup (6.7.1 is
  on GitHub's Windows Server 2025 image; `forkline.iss` needs 6.6).
- Install silently and compare the hash of the installed exe with the built one.
- Upload the installer as `installer-windows`. A second job, the only one with
  `contents: write`, puts all `installer-*` files on the draft release.

Different from tidemail:

- `FORKLINE_GITHUB_CLIENT_ID` comes from a repository variable (it is not a
  secret). A tag build fails when it is empty: sign-in in the browser would be
  missing.
- A `SHA256SUMS` file is added to the release.
- The lint and the tests must have passed for the tagged commit. "On `main`"
  alone does not prove it, because CI on `main` may still run or have failed.
  The job checks the CI result of the commit instead of running them again.
- The installed app is started once and must still run after some seconds.
  Check first that a GitHub machine, which has no graphics card, can do this.

Also: version 0.2.1, `license = "MIT"` in the crates, a file with the licences of the
dependencies and fonts in the installer, and the release steps in `README.md`.

### 2. CI on three systems

`ci.yml` runs the same lint and tests on Windows, macOS (arm64) and Ubuntu.
Fix what does not compile. The Linux job installs the packages from gpui-kit's
installation page. Nothing has been compiled there yet, so the size of this
step is not known.

### 3. App fixes

| Today | Change |
| --- | --- |
| `fl_db::default_data_dir` uses `LOCALAPPDATA`, else the current folder | `~/Library/Application Support/Forkline` and `$XDG_DATA_HOME/forkline` (else `~/.local/share/forkline`) |
| `fl_win::single_instance` always answers "first" outside Windows, so two processes can send a queued comment twice | A lock file in the data directory, and a local socket for "show" |
| `instance_key` lowers the case of the path | Only on Windows |
| `fl_sync::auth::entry` has a credential store only on Windows | `apple-native-keyring-store`; `zbus-secret-service-keyring-store` or `dbus-secret-service-keyring-store` |
| Shortcuts are bound to `ctrl-` | `cmd-` on macOS, also in the shown hints; `ctrl-tab` stays |

The single instance must work before any macOS or Linux build is given out.

### 4. macOS package

`Forkline.app` with an `Info.plist` and an `.icns` made from the logo, in a
`.dmg`. Apple silicon runs only code with at least an ad-hoc signature, so the
job adds one. The README says how to allow the app at its first start.

### 5. Linux packages

An AppImage and a `.deb`, built on Ubuntu 22.04, with a `.desktop` file and a
PNG icon. The `.deb` names its libraries and `git` as dependencies. Vulkan
drivers come from the user's system.

### 6. Install test

Each release job installs its package and starts the app once with `--offline`
and its own `--data-dir`. Linux needs a virtual display and a software Vulkan
driver for this.
