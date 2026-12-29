//! The app's icon in the system tray, next to the clock.

/// What the user asked for there.
pub enum TrayEvent {
    Show,
    Quit,
}

/// The icon; dropping it takes it out of the tray.
pub struct Tray {
    #[cfg(windows)]
    _icon: tray_icon::TrayIcon,
}

/// Put `app` into the system tray, with the icon of its window (resource 1).
/// A click shows the window; the menu has "Show" and "Quit". Call it on the
/// UI thread; `on_event` runs there too, outside of GPUI.
#[cfg(windows)]
pub fn tray(app: &str, on_event: impl Fn(TrayEvent) + Clone + Send + Sync + 'static) -> Result<Tray, Box<dyn std::error::Error>> {
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};

    let show = MenuItem::new(format!("Show {app}"), true, None);
    let quit = MenuItem::new("Quit", true, None);
    let menu = Menu::with_items(&[&show, &quit])?;
    // SAFETY: takes a plain id and returns a number, 0 if it fails.
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
    let icon = TrayIconBuilder::new()
        .with_tooltip(app)
        .with_icon(Icon::from_resource(1, Some((size, size)))?)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;

    let (show, quit, on_menu) = (show.id().clone(), quit.id().clone(), on_event.clone());
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if e.id == show {
            on_menu(TrayEvent::Show);
        } else if e.id == quit {
            on_menu(TrayEvent::Quit);
        }
    }));
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            on_event(TrayEvent::Show);
        }
    }));
    Ok(Tray { _icon: icon })
}

#[cfg(not(windows))]
pub fn tray(_app: &str, _on_event: impl Fn(TrayEvent) + Clone + Send + Sync + 'static) -> Result<Tray, Box<dyn std::error::Error>> {
    Err("only on Windows".into())
}
