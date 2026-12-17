//! Windows notification-area icon.
//!
//! Closing the main window on Windows hides it (see the `CloseRequested`
//! handler), so running agents keep working. This icon is the way back: a left
//! click opens Buzz, and its menu offers Open and Quit. Once the window is
//! hidden it is the way to quit, since Alt+F4 and the taskbar's Close only
//! close the window.
use std::{fs::OpenOptions, io::ErrorKind, path::Path};

use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, Runtime,
};

const TRAY_ID: &str = "buzz-tray";
const OPEN_ID: &str = "tray-open";
const QUIT_ID: &str = "tray-quit";
/// In the app data dir once the first close has said where Buzz went.
const CLOSE_HINT_MARKER: &str = "windows-close-hint-shown";

#[derive(Debug, PartialEq, Eq)]
enum TrayCommand {
    Open,
    Quit,
}

fn command(id: &str) -> Option<TrayCommand> {
    match id {
        OPEN_ID => Some(TrayCommand::Open),
        QUIT_ID => Some(TrayCommand::Quit),
        _ => None,
    }
}

/// Only a left-button release opens Buzz: the right button belongs to the
/// menu, and each click also reports a press.
fn opens(event: &TrayIconEvent) -> bool {
    matches!(
        event,
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
    )
}

/// Adds Buzz's icon, which lasts as long as the app.
pub(crate) fn install<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, OPEN_ID, "Open Buzz", true, None::<&str>)?,
            &MenuItem::with_id(app, QUIT_ID, "Quit Buzz", true, None::<&str>)?,
        ],
    )?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("Buzz")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match command(event.id.as_ref()) {
            Some(TrayCommand::Open) => crate::deep_links::focus_main(app),
            // The same exit as quitting from the app menu: agents stop with Buzz.
            Some(TrayCommand::Quit) => app.exit(0),
            None => {}
        })
        .on_tray_icon_event(|tray, event| {
            if opens(&event) {
                crate::deep_links::focus_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// Puts the taskbar's unread badge on Buzz's icon too, and says what it means
/// in the tooltip. Without the icon there is nothing to badge.
pub(crate) fn show_badge<R: Runtime>(
    app: &AppHandle<R>,
    label: Option<&str>,
    overlay: Option<&[u8]>,
    overlay_size: u32,
) -> tauri::Result<()> {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return Ok(());
    };
    let Some(icon) = app.default_window_icon() else {
        return Ok(());
    };
    let (width, height) = (icon.width(), icon.height());
    let image = match overlay {
        Some(overlay) => tauri::image::Image::new_owned(
            badged(icon.rgba(), width, height, overlay, overlay_size),
            width,
            height,
        ),
        None => icon.clone().to_owned(),
    };
    tray.set_icon(Some(image))?;
    tray.set_tooltip(Some(tooltip(label)))
}

fn tooltip(label: Option<&str>) -> String {
    match label {
        None => "Buzz".into(),
        Some("•") => "Buzz: unread messages".into(),
        Some(count) => format!("Buzz: {count} unread"),
    }
}

/// `base` with the square `overlay` drawn over its lower-right corner, at
/// the share of the icon a taskbar overlay takes.
fn badged(base: &[u8], width: u32, height: u32, overlay: &[u8], overlay_size: u32) -> Vec<u8> {
    let mut out = base.to_vec();
    let side = (width.min(height) * 5 / 8).max(1);
    let (left, top) = (width - side, height - side);
    // 4x4 samples per pixel, so the badge resamples cleanly in either direction.
    for y in 0..side {
        for x in 0..side {
            let mut sum = [0f32; 4];
            for sy in 0..4 {
                for sx in 0..4 {
                    let u = ((x as f32 + (sx as f32 + 0.5) / 4.0) * overlay_size as f32
                        / side as f32) as u32;
                    let v = ((y as f32 + (sy as f32 + 0.5) / 4.0) * overlay_size as f32
                        / side as f32) as u32;
                    let i = ((v.min(overlay_size - 1) * overlay_size + u.min(overlay_size - 1)) * 4)
                        as usize;
                    let a = overlay[i + 3] as f32 / 255.0;
                    for c in 0..3 {
                        sum[c] += overlay[i + c] as f32 * a;
                    }
                    sum[3] += a;
                }
            }
            let src_a = sum[3] / 16.0;
            if src_a == 0.0 {
                continue;
            }
            let i = (((top + y) * width + left + x) * 4) as usize;
            let dst_a = out[i + 3] as f32 / 255.0;
            let a = src_a + dst_a * (1.0 - src_a);
            for c in 0..3 {
                let src = sum[c] / 16.0; // premultiplied
                let dst = out[i + c] as f32 * dst_a;
                out[i + c] = ((src + dst * (1.0 - src_a)) / a).round().min(255.0) as u8;
            }
            out[i + 3] = (a * 255.0).round() as u8;
        }
    }
    out
}

/// Whether Buzz's icon is in the notification area, so a closed window can
/// come back.
pub(crate) fn installed<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.tray_by_id(TRAY_ID).is_some()
}

/// Whether this is the first close to report. Creating the marker is the
/// claim, so a marker that cannot be written skips the hint instead of
/// repeating it on every close.
fn first_close(data_dir: &Path) -> bool {
    let claimed = std::fs::create_dir_all(data_dir).and_then(|()| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(data_dir.join(CLOSE_HINT_MARKER))
    });
    match claimed {
        Ok(_) => true,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
        Err(error) => {
            eprintln!("Could not record the close hint: {error}");
            false
        }
    }
}

/// Closing quits most Windows apps, so the first close says once that Buzz is
/// still running and where its icon is.
pub(crate) fn hint_first_close<R: Runtime>(app: &AppHandle<R>) {
    let Ok(data_dir) = app.path().app_data_dir() else {
        return;
    };
    if !first_close(&data_dir) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let shown = crate::notifications::toast_app_id(&app).and_then(|id| {
            tauri_winrt_notification::Toast::new(&id)
                .title("Buzz is still running")
                .text1("Closing the window keeps Buzz in the notification area. Right-click its icon to quit.")
                .show()
                .map_err(|e| e.to_string())
        });
        if let Err(error) = shown {
            eprintln!("Could not show the close hint: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::{tray::TrayIconId, PhysicalPosition, Rect};

    fn click(button: MouseButton, button_state: MouseButtonState) -> TrayIconEvent {
        TrayIconEvent::Click {
            id: TrayIconId::new(TRAY_ID),
            position: PhysicalPosition::new(0.0, 0.0),
            rect: Rect::default(),
            button,
            button_state,
        }
    }

    #[test]
    fn installed_only_after_install() {
        let app = tauri::test::mock_builder()
            .build(crate::app_context())
            .expect("mock app");
        assert!(!installed(app.handle()));
        install(app.handle()).expect("tray icon");
        assert!(installed(app.handle()));
    }

    #[test]
    fn badge_covers_the_lower_right_corner_only() {
        let (w, h) = (32, 32);
        let base: Vec<u8> = [10, 20, 30, 255].repeat((w * h) as usize);
        let overlay: Vec<u8> = [200, 0, 0, 255].repeat(16 * 16);
        let out = badged(&base, w, h, &overlay, 16);
        let px = |x: u32, y: u32| &out[((y * w + x) * 4) as usize..][..4];
        assert_eq!(px(0, 0), &[10, 20, 30, 255]);
        assert_eq!(px(11, 31), &[10, 20, 30, 255], "left of the badge");
        assert_eq!(px(31, 11), &[10, 20, 30, 255], "above the badge");
        assert_eq!(px(12, 12), &[200, 0, 0, 255]);
        assert_eq!(px(31, 31), &[200, 0, 0, 255]);
    }

    #[test]
    fn badge_keeps_the_icon_through_transparent_overlay_and_onto_a_clear_icon() {
        let clear = vec![0u8; 8 * 8 * 4];
        let half: Vec<u8> = [255, 255, 255, 128].repeat(4);
        let out = badged(&clear, 8, 8, &half, 2);
        assert_eq!(&out[(7 * 8 + 7) * 4..][..4], &[255, 255, 255, 128]);
        let base: Vec<u8> = [10, 20, 30, 255].repeat(64);
        let none = vec![0u8; 2 * 2 * 4];
        assert_eq!(badged(&base, 8, 8, &none, 2), base);
    }

    #[test]
    fn tooltip_says_what_the_badge_means() {
        assert_eq!(tooltip(None), "Buzz");
        assert_eq!(tooltip(Some("•")), "Buzz: unread messages");
        assert_eq!(tooltip(Some("12")), "Buzz: 12 unread");
    }

    #[test]
    fn menu_items_open_and_quit() {
        assert_eq!(command(OPEN_ID), Some(TrayCommand::Open));
        assert_eq!(command(QUIT_ID), Some(TrayCommand::Quit));
        assert_eq!(command(""), None);
    }

    #[test]
    fn close_hint_once_per_data_dir() {
        let root = tempfile::tempdir().unwrap();
        // A fresh install can close before anything else creates the dir.
        let data_dir = root.path().join("app");
        assert!(first_close(&data_dir));
        assert!(data_dir.join(CLOSE_HINT_MARKER).exists());
        assert!(!first_close(&data_dir));
    }

    #[test]
    fn close_hint_skipped_when_unrecordable() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("file");
        std::fs::write(&file, b"").unwrap();
        assert!(!first_close(&file));
        assert!(!first_close(&file));
    }

    #[test]
    fn only_a_left_release_opens_buzz() {
        assert!(opens(&click(MouseButton::Left, MouseButtonState::Up)));
        assert!(!opens(&click(MouseButton::Left, MouseButtonState::Down)));
        assert!(!opens(&click(MouseButton::Right, MouseButtonState::Up)));
        assert!(!opens(&TrayIconEvent::Enter {
            id: TrayIconId::new(TRAY_ID),
            position: PhysicalPosition::new(0.0, 0.0),
            rect: Rect::default(),
        }));
    }
}
