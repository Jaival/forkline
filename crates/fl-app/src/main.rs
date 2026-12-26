//! Forkline GPUI app. See docs/adr/0001-gpui.md.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account_block;
mod accounts;
mod activity;
mod appearance;
mod assets;
mod bench;
mod drafts;
mod fonts;
mod github;
mod icons;
mod menu_preview;
mod merge_batch;
mod motion;
mod nav;
mod palette;
mod parts;
mod rail;
mod recents;
mod repo_color;
mod sidebar;
mod signin;
mod store;
mod sync_text;
mod sync_watch;
mod text;
mod theme;
mod titlebar;
mod tray;
mod undo;
#[cfg(test)]
mod test_support;
mod view_ref;
mod views;
mod workspace;

use std::path::PathBuf;

use fl_db::queries::layout;
use fl_win::TrayEvent;
use gpui_kit::{AppContext as _, Bounds, WindowBounds, WindowOptions, px, size};

use crate::workspace::Workspace;

#[derive(Default)]
struct Args {
    /// `--data-dir <path>`: use this folder instead of %LOCALAPPDATA%\Forkline.
    data_dir: Option<PathBuf>,
    /// `--bench <out.json>`: offline, default layout, write timings, exit.
    bench_out: Option<PathBuf>,
    /// `--offline`: do not start sync (looking at fake data).
    offline: bool,
    /// `--appearance`: open the "Appearance…" dialog at launch (screenshots).
    appearance: bool,
    /// `--appearance-fonts`: the same, on its Fonts tab.
    appearance_fonts: bool,
    /// `--appearance-icons`: the same, on its Icons tab.
    appearance_icons: bool,
    /// `--open-menu <name>`: show dropdown menus at launch (screenshots; see
    /// `menu_preview.rs`).
    open_menu: Option<&'static str>,
}

impl Args {
    fn parse(mut it: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut a = Self::default();
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--data-dir" => a.data_dir = Some(it.next().ok_or("--data-dir needs a path")?.into()),
                "--offline" => a.offline = true,
                "--appearance" => a.appearance = true,
                "--appearance-fonts" => a.appearance_fonts = true,
                "--appearance-icons" => a.appearance_icons = true,
                "--open-menu" => {
                    let name = it.next().ok_or("--open-menu needs a menu name")?;
                    let known = menu_preview::NAMES.iter().copied().find(|n| *n == name);
                    a.open_menu = Some(known.ok_or_else(|| format!("unknown menu: {name} (one of {})", menu_preview::NAMES.join(", ")))?);
                }
                "--bench" => a.bench_out = Some(it.next().ok_or("--bench needs an output path")?.into()),
                other => return Err(format!("unknown argument: {other}")),
            }
        }
        Ok(a)
    }
}

/// The main window draws its own title bar (`titlebar.rs`), so it takes the
/// kit's `TitleBar::window_options` (a transparent title bar: on Windows the
/// client area covers the caption). G2 measured it at `diff_scroll_fps` 103;
/// G3 step 4 found that was battery power, not the title bar: on AC both
/// frames run at 240 fps (`docs/handoff/archive/2026-12-10.md`, G3 step 4).
///
/// On Windows the window opens hidden; `main` shows it cloaked and uncloaks
/// it after its first frame (GPUI draws no frames for a hidden window), so
/// no blank window shows during startup.
fn window_options(bounds: Bounds<gpui_kit::Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(800.), px(500.))),
        show: !cfg!(windows),
        ..gpui_kit::component::TitleBar::window_options()
    }
}

/// The single-instance key of a data directory: its full path, lower case
/// (Windows paths ignore case).
fn instance_key(data_dir: &std::path::Path) -> String {
    let full = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    full.to_string_lossy().to_lowercase()
}

fn main() {
    let main_ms = bench::epoch_ms();
    // Until the first frame; a launch can otherwise run on the slow cores.
    fl_win::set_full_speed(true);
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("forkline: {e}");
            std::process::exit(2);
        }
    };
    let bench_out = args.bench_out;
    let bench = bench_out.is_some();
    let offline = bench || args.offline;
    let open_appearance = (args.appearance || args.appearance_fonts || args.appearance_icons) && !bench;
    let (appearance_fonts, appearance_icons) = (args.appearance_fonts, args.appearance_icons);
    let open_menu = args.open_menu.filter(|_| !bench);
    let data_dir = args.data_dir.unwrap_or_else(fl_db::default_data_dir);
    // One app per data directory (see `fl_win::single_instance`). Bench runs
    // skip it: a run must not exit because the last one is still closing.
    let instance = if bench { None } else { Some(fl_win::single_instance(&instance_key(&data_dir))) };
    let listener = match instance {
        Some(fl_win::Instance::Other) => {
            eprintln!("forkline: already running on this data directory; showed its window");
            return;
        }
        Some(fl_win::Instance::First(listener)) => Some(listener),
        None => None,
    };

    let app = gpui_kit::application().with_assets(assets::AppAssets);
    let app_ms = bench::epoch_ms();
    app.run(move |cx| {
        let run_ms = bench::epoch_ms();
        gpui_kit::init(cx);
        // A/B bench runs: the same build with every transition off.
        if std::env::var_os("FORKLINE_REDUCE_MOTION").is_some_and(|v| v == "1") {
            cx.set_reduce_motion(true);
        }
        let kit_ms = bench::epoch_ms();
        workspace::init(cx);
        recents::init(cx);
        tray::init(cx);
        views::init(cx);
        signin::init(cx);
        appearance::init(cx);
        merge_batch::init(cx);
        if let Some(out) = bench_out.clone() {
            bench::init(out, &[("main", main_ms), ("app_created", app_ms), ("run_callback", run_ms), ("kit_init", kit_ms)], cx);
        }
        if let Err(e) = accounts::Accounts::init(&data_dir, fl_sync::Config::github(), offline, bench, cx) {
            eprintln!("forkline: cannot open the database: {e:#}");
            cx.quit();
            return;
        }
        bench::mark("store_ready", cx);

        let store = accounts::Accounts::active(cx);
        let [mode, dark, light, accent, ui_font, mono_font, mask, font_size, list_icons] = store
            .read(cx)
            .db()
            .read(|c| {
                Ok(["theme", "colors_dark", "colors_light", "accent", "ui_font", "mono_font", "mask_secrets", "font_size", icons::LIST_ICONS_KEY]
                    .map(|key| layout::setting(c, key).ok().flatten()))
            })
            .unwrap_or_default();
        let mode = theme::mode_from_setting(mode.as_deref());
        cx.set_global(theme::Choices { mode, ..theme::Choices::from_settings(dark.as_deref(), light.as_deref(), accent.as_deref()) });
        cx.set_global(fonts::Fonts::from_settings(ui_font.as_deref(), mono_font.as_deref(), mask.as_deref(), font_size.as_deref()));
        cx.set_global(icons::ListIcons::from_setting(list_icons.as_deref()));
        let picked = store.read(cx).db().read(fl_db::queries::repo::colors).unwrap_or_default();
        cx.set_global(theme::RepoColors::new(picked));
        theme::apply(mode, None, cx);
        fonts::prewarm(cx.global::<fonts::Fonts>(), cx);

        let options = window_options(Bounds::centered(None, size(px(1400.), px(900.)), cx));
        let (handle, ws) = gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title("Forkline");
            theme::sync_title_bar(window, cx.global::<theme::Palette>().dark);
            // GPUI places, shows and activates the window (and restores it
            // if it opens minimized); the cloak keeps it off screen until its
            // first frame. If no frame comes in 2 s, uncloak it anyway.
            if let Some(hwnd) = theme::hwnd(window) {
                fl_win::set_cloaked(hwnd, true);
                window.on_next_frame(move |_, _| fl_win::set_cloaked(hwnd, false));
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
                        fl_win::set_cloaked(hwnd, false);
                    })
                    .detach();
            }
            window.activate_window();
            window.on_next_frame(|_, _| fl_win::set_full_speed(false));
            // Launch does not wait for the other accounts.
            window.on_next_frame(|_, cx| accounts::Accounts::open_background(cx));
            let ws = cx.new(|cx| Workspace::new(!bench, window, cx));
            if open_appearance {
                ws.update(cx, |ws, cx| {
                    ws.open_appearance(window, cx);
                    if appearance_fonts && let Some(dialog) = ws.appearance() {
                        dialog.update(cx, |dialog, cx| dialog.show_fonts(cx));
                    }
                    if appearance_icons && let Some(dialog) = ws.appearance() {
                        dialog.update(cx, |dialog, cx| dialog.show_icons(cx));
                    }
                });
            }
            if let Some(name) = open_menu {
                let menus = menu_preview::build(name, &ws, window, cx);
                ws.update(cx, |ws, cx| ws.preview_menus(menus, cx));
            }
            ws
        })
        .expect("cannot open the main window");
        bench::mark("window_open", cx);
        if let Some(listener) = listener {
            let (tx, rx) = async_channel::unbounded();
            // A later launch on this data directory brings this window up.
            let later = tx.clone();
            listener.listen(move || {
                let _ = later.send_blocking(TrayEvent::Show);
            });
            match fl_win::tray("Forkline", move |event| {
                let _ = tx.send_blocking(event);
            }) {
                Ok(tray) => {
                    cx.set_global(workspace::InTray);
                    // Windows keeps the icon of a process that ends with it.
                    let mut tray = Some(tray);
                    cx.on_app_quit(move |_| {
                        drop(tray.take());
                        async {}
                    })
                    .detach();
                }
                Err(e) => eprintln!("forkline: no icon in the system tray: {e}"),
            }
            cx.spawn(async move |cx| {
                while let Ok(event) = rx.recv().await {
                    let _ = handle.update(cx, |_, window, cx| match event {
                        TrayEvent::Show => workspace::show(window, cx),
                        TrayEvent::Quit => {
                            if workspace::may_quit(window, cx) {
                                window.remove_window();
                            }
                        }
                    });
                }
            })
            .detach();
        }
        if bench {
            let _ = handle.update(cx, |_, window, cx| {
                window.spawn(cx, async move |cx| bench::run(ws, cx.clone()).await).detach();
            });
        }
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn the_main_window_draws_its_own_title_bar() {
        let options = super::window_options(Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.))));
        assert!(options.titlebar.is_some_and(|t| t.appears_transparent), "titlebar.rs draws the caption");
        assert!(options.app_owns_titlebar_drag);
    }
}
