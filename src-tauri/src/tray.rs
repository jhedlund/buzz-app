//! Windows notification-area icon.
//!
//! Closing the main window on Windows hides it (see the `CloseRequested`
//! handler), so running agents keep working. This icon is the way back: a left
//! click opens Buzz, and its menu offers Open and Quit. Once the window is
//! hidden it is the way to quit, since Alt+F4 and the taskbar's Close only
//! close the window.
use std::{
    fs::OpenOptions,
    io::ErrorKind,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::Duration,
};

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
pub(crate) fn show_badge<R: Runtime>(app: &AppHandle<R>, label: Option<&str>) -> tauri::Result<()> {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return Ok(());
    };
    let Some(icon) = app.default_window_icon() else {
        return Ok(());
    };
    let image = match label {
        Some(label) => {
            let size = small_icon_size();
            tauri::image::Image::new_owned(
                badged(icon.rgba(), icon.width(), icon.height(), size, label),
                size,
                size,
            )
        }
        None => icon.clone().to_owned(),
    };
    tray.set_icon(Some(image))?;
    tray.set_tooltip(Some(tooltip(label)))
}

/// The notification area's icon size in pixels: 16 at 100% scaling.
fn small_icon_size() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
    // SAFETY: GetSystemMetrics takes no pointers and has no preconditions.
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
    u32::try_from(size)
        .ok()
        .filter(|size| (12..=64).contains(size))
        .unwrap_or(16)
}

/// The taskbar overlay last drawn, and its side. Hiding the window removes
/// its taskbar button, and Windows forgets the overlay with it.
static OVERLAY: Mutex<Option<(Vec<u8>, u32)>> = Mutex::new(None);
/// Whether the window was closed to this icon since the overlay was last
/// put back.
static HIDDEN: AtomicBool = AtomicBool::new(false);

/// Draws `overlay` on the window's taskbar button and remembers it. The
/// cache stays locked while the overlay is handed to the window, so this and
/// a restore reach the window in the order they read the cache.
pub(crate) fn set_overlay<R: Runtime>(
    window: &tauri::Window<R>,
    overlay: Option<&[u8]>,
    size: u32,
) -> tauri::Result<()> {
    let mut current = OVERLAY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    window.set_overlay_icon(overlay.map(|rgba| tauri::image::Image::new(rgba, size, size)))?;
    *current = overlay.map(|rgba| (rgba.to_vec(), size));
    Ok(())
}

/// Draws the remembered overlay, read now rather than when the redraw was
/// scheduled, so a badge cleared in between stays cleared.
fn redraw_overlay<R: Runtime>(window: &tauri::Window<R>) {
    let current = OVERLAY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let icon = current
        .as_ref()
        .map(|(rgba, size)| tauri::image::Image::new(rgba, *size, *size));
    if let Err(error) = window.set_overlay_icon(icon) {
        eprintln!("Could not restore the taskbar badge: {error}");
    }
}

/// The window closed to this icon, taking its taskbar button with it.
pub(crate) fn hidden() {
    HIDDEN.store(true, Ordering::Release);
}

/// The window is shown again with a new taskbar button: draw the badge on it.
/// Explorer creates the button asynchronously, so draw it once more shortly
/// after in case the first attempt landed before the button existed.
pub(crate) fn restore_overlay<R: Runtime>(window: &tauri::Window<R>) {
    if !HIDDEN.swap(false, Ordering::AcqRel) {
        return;
    }
    redraw_overlay(window);
    let window = window.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        let target = window.clone();
        // On the main thread, like the badge command, so the two cannot
        // interleave.
        if let Err(error) = window.run_on_main_thread(move || redraw_overlay(&target)) {
            eprintln!("Could not restore the taskbar badge: {error}");
        }
    });
}

fn tooltip(label: Option<&str>) -> String {
    match label {
        None => "Buzz".into(),
        Some("•") => "Buzz: unread messages".into(),
        Some(count) => format!("Buzz: {count} unread"),
    }
}

/// `base` resampled to `size` pixels with the badge in its top-right corner,
/// where the taskbar shows its own. The badge is drawn at the final size, not
/// scaled down from a larger one, so its digit stays sharp; at this size two
/// digits don't fit, so 10 and up read "9+".
fn badged(base: &[u8], width: u32, height: u32, size: u32, label: &str) -> Vec<u8> {
    let mut out = resample(base, width, height, size);
    let side = (size * 5 + 4) / 8;
    let left = size - side;
    let radius = side as f32 / 2.0;
    for y in 0..side {
        for x in 0..side {
            let mut covered = 0u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let dx = x as f32 + (sx as f32 + 0.5) / 4.0 - radius;
                    let dy = y as f32 + (sy as f32 + 0.5) / 4.0 - radius;
                    if dx * dx + dy * dy <= radius * radius {
                        covered += 1;
                    }
                }
            }
            if covered > 0 {
                let i = ((y * size + left + x) * 4) as usize;
                over(&mut out[i..i + 4], BADGE_RED, covered as f32 / 16.0);
            }
        }
    }
    let text = match label.chars().count() {
        1 => label,
        _ => "9+",
    };
    let glyphs: Vec<[u8; 5]> = text
        .chars()
        .filter_map(crate::dock::overlay::glyph)
        .collect();
    if glyphs.is_empty() {
        return out;
    }
    let columns = (glyphs.len() * 4 - 1) as u32;
    let scale = (1..=4)
        .rev()
        .find(|scale| columns * scale + 2 <= side && 5 * scale + 4 <= side)
        .unwrap_or(1);
    let text_left = left + side.saturating_sub(columns * scale).div_ceil(2);
    let text_top = side.saturating_sub(5 * scale).div_ceil(2);
    for (n, rows) in glyphs.iter().enumerate() {
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..3 {
                if bits & (4 >> col) == 0 {
                    continue;
                }
                for py in 0..scale {
                    for px in 0..scale {
                        let x = text_left + (n as u32 * 4 + col) * scale + px;
                        let y = text_top + row as u32 * scale + py;
                        if x < size && y < size {
                            let i = ((y * size + x) * 4) as usize;
                            out[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
                        }
                    }
                }
            }
        }
    }
    out
}

const BADGE_RED: [u8; 3] = [0xD1, 0x34, 0x38];

/// `color` at `alpha` over the straight-alpha pixel `dst`.
fn over(dst: &mut [u8], color: [u8; 3], alpha: f32) {
    let dst_a = dst[3] as f32 / 255.0;
    let a = alpha + dst_a * (1.0 - alpha);
    for c in 0..3 {
        let mixed = color[c] as f32 * alpha + dst[c] as f32 * dst_a * (1.0 - alpha);
        dst[c] = (mixed / a).round().min(255.0) as u8;
    }
    dst[3] = (a * 255.0).round() as u8;
}

/// A box-filtered square copy of the RGBA image, `size` pixels a side.
fn resample(rgba: &[u8], width: u32, height: u32, size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        let (y0, y1) = (
            y * height / size,
            ((y + 1) * height / size).max(y * height / size + 1),
        );
        for x in 0..size {
            let (x0, x1) = (
                x * width / size,
                ((x + 1) * width / size).max(x * width / size + 1),
            );
            let mut sum = [0f64; 4];
            for sy in y0..y1.min(height) {
                for sx in x0..x1.min(width) {
                    let i = ((sy * width + sx) * 4) as usize;
                    let a = rgba[i + 3] as f64;
                    for c in 0..3 {
                        sum[c] += rgba[i + c] as f64 * a;
                    }
                    sum[3] += a;
                }
            }
            let count = ((y1.min(height) - y0) * (x1.min(width) - x0)) as f64;
            let i = ((y * size + x) * 4) as usize;
            if sum[3] > 0.0 {
                for c in 0..3 {
                    out[i + c] = (sum[c] / sum[3]).round() as u8;
                }
            }
            out[i + 3] = (sum[3] / count).round() as u8;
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

    fn white(rgba: &[u8], size: u32) -> Vec<(u32, u32)> {
        rgba.chunks(4)
            .enumerate()
            .filter(|(_, p)| p == &[255, 255, 255, 255])
            .map(|(i, _)| (i as u32 % size, i as u32 / size))
            .collect()
    }

    #[test]
    fn tray_badge_sits_top_right_at_the_tray_size_with_a_sharp_digit() {
        let base: Vec<u8> = [10, 20, 30, 255].repeat(64 * 64);
        let out = badged(&base, 64, 64, 16, "1");
        assert_eq!(out.len(), 16 * 16 * 4);
        let px = |x: u32, y: u32| &out[((y * 16 + x) * 4) as usize..][..4];
        assert_eq!(px(0, 15), &[10, 20, 30, 255], "bottom-left keeps the icon");
        assert_eq!(px(0, 0), &[10, 20, 30, 255], "top-left keeps the icon");
        assert_eq!(
            px(15, 15),
            &[10, 20, 30, 255],
            "bottom-right keeps the icon"
        );
        assert_eq!(&px(8, 5)[..3], &BADGE_RED, "disc fills its middle");
        let digit = white(&out, 16);
        // "1" is 8 pixels of the 3x5 font at 1:1.
        assert_eq!(digit.len(), 8);
        assert!(digit.iter().all(|&(x, y)| x >= 6 && y < 10));
    }

    #[test]
    fn tray_badge_shows_nine_plus_for_two_digits_and_no_digit_for_the_dot() {
        let base = vec![0u8; 32 * 32 * 4];
        let nine_plus = badged(&base, 32, 32, 16, "9+");
        assert_eq!(badged(&base, 32, 32, 16, "42"), nine_plus);
        assert_eq!(badged(&base, 32, 32, 16, "99+"), nine_plus);
        assert!(white(&badged(&base, 32, 32, 16, "•"), 16).is_empty());
        // Larger tray icons scale the digit up while it still fits the disc.
        assert_eq!(white(&badged(&base, 32, 32, 32, "1"), 32).len(), 8 * 3 * 3);
    }

    #[test]
    fn resample_averages_without_darkening_transparent_edges() {
        let mut half = [255u8, 0, 0, 255].repeat(2);
        half.extend([0, 0, 0, 0].repeat(2));
        // 2x2: top row opaque red, bottom row clear, to one pixel.
        assert_eq!(resample(&half, 2, 2, 1), vec![255, 0, 0, 128]);
    }

    #[test]
    fn tooltip_says_what_the_badge_means() {
        assert_eq!(tooltip(None), "Buzz");
        assert_eq!(tooltip(Some("•")), "Buzz: unread messages");
        assert_eq!(tooltip(Some("12")), "Buzz: 12 unread");
    }

    #[test]
    fn a_redraw_draws_the_badge_as_it_is_when_it_runs() {
        let app = tauri::test::mock_builder()
            .build(crate::app_context())
            .expect("mock app");
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .expect("mock window");
        let window = window.as_ref().window();
        let cached = || OVERLAY.lock().unwrap().clone();
        set_overlay(&window, Some(&[1, 2, 3, 4]), 1).unwrap();
        // A redraw is scheduled while the badge shows, then the badge clears
        // before it runs: it must not bring the old badge back.
        set_overlay(&window, None, 1).unwrap();
        redraw_overlay(&window);
        assert_eq!(cached(), None);
        set_overlay(&window, Some(&[5, 6, 7, 8]), 1).unwrap();
        redraw_overlay(&window);
        assert_eq!(cached(), Some((vec![5, 6, 7, 8], 1)));
        set_overlay(&window, None, 1).unwrap();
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
