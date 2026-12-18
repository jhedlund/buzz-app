//! Dock and banner permissions share one macOS UserNotifications settings source.
//! Windows draws the same badge as a taskbar overlay, which needs no permission.
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Permission {
    #[cfg(target_os = "macos")]
    Default,
    #[cfg(target_os = "macos")]
    Setup,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    Enabled,
    #[cfg(target_os = "macos")]
    Disabled,
    #[cfg(target_os = "macos")]
    Denied,
    // Windows always reports Enabled.
    #[cfg(not(target_os = "windows"))]
    Unavailable,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn badge_label(unread: bool, label: Option<String>) -> Result<Option<String>, String> {
    if !unread {
        return Ok(None);
    }
    match label {
        None => Ok(Some("•".into())),
        Some(label)
            if label == "99+"
                || matches!(label.as_bytes(), [b'1'..=b'9'] | [b'1'..=b'9', b'0'..=b'9']) =>
        {
            Ok(Some(label))
        }
        Some(_) => Err("Dock badge labels must be 1 through 99 or 99+".into()),
    }
}

#[tauri::command]
pub(crate) fn unread_indicator_set<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    unread: bool,
    label: Option<String>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Dock badges belong to the main window".into());
    }
    #[cfg(target_os = "macos")]
    return window
        .set_badge_label(badge_label(unread, label)?)
        .map_err(|e| e.to_string());
    #[cfg(target_os = "windows")]
    return {
        use tauri::Manager;
        let size = overlay::size();
        let label = badge_label(unread, label)?;
        let overlay = label.as_deref().map(|label| overlay::render(label, size));
        crate::tray::set_overlay(&window.as_ref().window(), overlay.as_deref(), size)
            .map_err(|e| e.to_string())?;
        // A closed window leaves the taskbar, so the notification-area icon
        // shows that something is unread.
        crate::tray::show_badge(window.app_handle(), label.as_deref()).map_err(|e| e.to_string())
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (unread, label);
        Err("Unread badges are only available on macOS and Windows".into())
    }
}

#[tauri::command]
pub(crate) async fn dock_permission<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    request: bool,
) -> Result<Permission, String> {
    if window.label() != "main" {
        return Err("Dock badges belong to the main window".into());
    }
    #[cfg(target_os = "macos")]
    return tauri::async_runtime::spawn_blocking(move || macos::permission(request))
        .await
        .map_err(|error| error.to_string())?;
    #[cfg(target_os = "windows")]
    {
        let _ = request;
        Ok(Permission::Enabled)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = request;
        Ok(Permission::Unavailable)
    }
}

/// The taskbar overlay: a red disc holding the count, or empty for the dot.
#[cfg(any(target_os = "windows", test))]
pub(crate) mod overlay {
    const RED: [u8; 3] = [0xD1, 0x34, 0x38];

    /// The size Windows draws an overlay at: its small-icon size, 16 at 100%
    /// scaling, and never smaller, since "99+" needs 13 columns. Drawing at
    /// that size keeps the digits on whole pixels rather than leaving Windows
    /// to shrink them.
    #[cfg(target_os = "windows")]
    pub(crate) fn size() -> u32 {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
        // SAFETY: GetSystemMetrics takes no pointers and has no preconditions.
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
        u32::try_from(size)
            .ok()
            .filter(|size| (16..=64).contains(size))
            .unwrap_or(16)
    }

    /// A 4x7 glyph ('+' is 3 wide): its width and rows, leftmost column in
    /// bit 3.
    fn glyph(c: char) -> Option<(usize, [u8; 7])> {
        Some(match c {
            '0' => (4, [6, 9, 9, 9, 9, 9, 6]),
            '1' => (4, [2, 6, 2, 2, 2, 2, 7]),
            '2' => (4, [6, 9, 1, 2, 4, 8, 15]),
            '3' => (4, [6, 9, 1, 6, 1, 9, 6]),
            '4' => (4, [2, 6, 10, 10, 15, 2, 2]),
            '5' => (4, [15, 8, 14, 1, 1, 9, 6]),
            '6' => (4, [6, 8, 14, 9, 9, 9, 6]),
            '7' => (4, [15, 1, 2, 2, 4, 4, 4]),
            '8' => (4, [6, 9, 9, 6, 9, 9, 6]),
            '9' => (4, [6, 9, 9, 7, 1, 1, 6]),
            '+' => (3, [0, 0, 4, 14, 4, 0, 0]),
            _ => return None,
        })
    }

    /// The overlay, `size` pixels a side, as RGBA.
    pub(crate) fn render(label: &str, size: u32) -> Vec<u8> {
        let size = size as usize;
        let mut rgba = vec![0u8; size * size * 4];
        // 4x4 supersampling keeps the disc edge smooth.
        let radius = size as f32 / 2.0;
        for y in 0..size {
            for x in 0..size {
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
                let i = (y * size + x) * 4;
                rgba[i..i + 3].copy_from_slice(&RED);
                rgba[i + 3] = (covered * 255 / 16) as u8;
            }
        }
        let glyphs: Vec<(usize, [u8; 7])> = label.chars().filter_map(glyph).collect();
        if glyphs.is_empty() {
            return rgba;
        }
        // Whole-pixel scale only, so every stroke stays sharp.
        let scale = (size / 16).max(1);
        let columns = glyphs.iter().map(|(width, _)| width + 1).sum::<usize>() - 1;
        let left = size.saturating_sub(columns * scale) / 2;
        let top = size.saturating_sub(7 * scale).div_ceil(2);
        let mut x0 = left;
        for (width, rows) in &glyphs {
            for (row, bits) in rows.iter().enumerate() {
                for col in 0..*width {
                    if bits & (8 >> col) == 0 {
                        continue;
                    }
                    for py in 0..scale {
                        for px in 0..scale {
                            let (x, y) = (x0 + col * scale + px, top + row * scale + py);
                            if x < size && y < size {
                                let i = (y * size + x) * 4;
                                rgba[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
                            }
                        }
                    }
                }
            }
            x0 += (width + 1) * scale;
        }
        rgba
    }
}

#[cfg(test)]
mod tests {
    use super::{badge_label, overlay};

    fn white(rgba: &[u8], size: usize) -> Vec<(usize, usize)> {
        rgba.chunks(4)
            .enumerate()
            .filter(|(_, p)| p == &[255, 255, 255, 255])
            .map(|(i, _)| (i % size, i / size))
            .collect()
    }

    #[test]
    fn overlay_draws_a_plain_disc_for_the_dot_and_keeps_counts_inside_it() {
        for size in [16usize, 20, 24, 32] {
            let dot = overlay::render("•", size as u32);
            assert_eq!(dot.len(), size * size * 4);
            assert!(white(&dot, size).is_empty());
            assert_eq!(dot[(size / 2 * size + size / 2) * 4 + 3], 255);
            assert_eq!(dot[3], 0, "corners stay transparent");
            let r = size as f32 / 2.0;
            for label in ["1", "2", "8", "42", "99", "99+"] {
                let text = white(&overlay::render(label, size as u32), size);
                assert!(!text.is_empty(), "{label} draws text at {size}");
                for (x, y) in text {
                    let (dx, dy) = (x as f32 + 0.5 - r, y as f32 + 0.5 - r);
                    assert!(dx * dx + dy * dy < r * r, "{label} at {x},{y} in {size}");
                }
            }
        }
        assert_ne!(
            white(&overlay::render("42", 16), 16),
            white(&overlay::render("24", 16), 16)
        );
    }

    #[test]
    fn overlay_digits_land_on_whole_pixels_at_the_small_icon_size() {
        let two = white(&overlay::render("2", 16), 16);
        let rows: Vec<String> = (5..12)
            .map(|y| {
                (6..10)
                    .map(|x| if two.contains(&(x, y)) { '#' } else { '.' })
                    .collect()
            })
            .collect();
        assert_eq!(
            rows,
            [".##.", "#..#", "...#", "..#.", ".#..", "#...", "####"]
        );
        // At 200% each stroke is two pixels wide, never blurred.
        assert_eq!(white(&overlay::render("2", 32), 32).len(), two.len() * 4);
    }

    #[test]
    fn numeric_labels_replace_the_dot_until_the_indicator_clears() {
        assert_eq!(badge_label(true, None).unwrap(), Some("•".into()));
        assert_eq!(
            badge_label(true, Some("3".into())).unwrap(),
            Some("3".into())
        );
        assert_eq!(
            badge_label(true, Some("99+".into())).unwrap(),
            Some("99+".into())
        );
        assert_eq!(badge_label(false, Some("anything".into())).unwrap(), None);
        assert!(badge_label(true, Some("0".into())).is_err());
        assert!(badge_label(true, Some("100".into())).is_err());
        assert!(badge_label(true, Some("+1".into())).is_err());
        assert!(badge_label(true, Some("01".into())).is_err());
        assert!(badge_label(true, Some("hello".into())).is_err());
    }
}

#[cfg(target_os = "macos")]
pub(crate) use macos::{bundled, notification_permission, notification_request};

#[cfg(target_os = "macos")]
mod macos {
    use super::Permission;
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSBundle, NSError};
    use objc2_user_notifications::{
        UNAuthorizationOptions as Options, UNAuthorizationStatus as Authorization,
        UNNotificationSetting as Setting, UNNotificationSettings, UNUserNotificationCenter,
    };
    use std::{path::Path, ptr::NonNull, sync::mpsc, time::Duration};

    pub(crate) fn bundled() -> bool {
        let bundle = NSBundle::mainBundle();
        bundle.bundleIdentifier().is_some()
            && bundle.executablePath().is_some_and(|executable| {
                bundle_layout(
                    Path::new(&bundle.bundlePath().to_string()),
                    Path::new(&executable.to_string()),
                )
            })
    }
    fn bundle_layout(bundle: &Path, executable: &Path) -> bool {
        let Some(macos) = executable.parent() else {
            return false;
        };
        let Some(contents) = macos.parent() else {
            return false;
        };
        bundle.extension().is_some_and(|ext| ext == "app")
            && macos.file_name() == Some("MacOS".as_ref())
            && contents.file_name() == Some("Contents".as_ref())
            && contents.parent() == Some(bundle)
    }
    pub(super) fn settings() -> Result<(Authorization, Setting), String> {
        // Calling UNUserNotificationCenter outside an app bundle raises an ObjC
        // exception. Check actual identity/layout, including for debug bundles.
        if !bundled() {
            return Err("Dock permission requires a bundled macOS app".into());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let handler = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
            // SAFETY: Apple's completion parameter is valid for this callback.
            let settings = unsafe { settings.as_ref() };
            let _ = tx.send((settings.authorizationStatus(), settings.badgeSetting()));
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .getNotificationSettingsWithCompletionHandler(&handler);
        rx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| "Dock settings request timed out".into())
    }
    pub(super) fn authorize(options: Options) -> Result<(), String> {
        if !bundled() {
            return Err("Dock permission requires a bundled macOS app".into());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let handler = RcBlock::new(move |_: Bool, error: *mut NSError| {
            // SAFETY: Apple's optional error is valid for this callback.
            let error = unsafe { error.as_ref() };
            let _ = tx.send(error.map_or(Ok(()), |error| Err(error.to_string())));
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .requestAuthorizationWithOptions_completionHandler(options, &handler);
        rx.recv_timeout(Duration::from_secs(60))
            .map_err(|_| "Dock authorization request timed out".to_string())?
    }
    fn options(authorization: Authorization, badge: Setting, explicit: bool) -> Option<Options> {
        if !explicit {
            None
        } else if authorization == Authorization::NotDetermined {
            Some(Options::Alert | Options::Sound | Options::Badge)
        } else if authorization == Authorization::Authorized && badge == Setting::NotSupported {
            Some(Options::Badge)
        } else {
            None
        }
    }
    fn project(authorization: Authorization, badge: Setting) -> Permission {
        if authorization == Authorization::NotDetermined {
            Permission::Default
        } else if authorization == Authorization::Denied {
            Permission::Denied
        } else if authorization == Authorization::Authorized && badge == Setting::NotSupported {
            Permission::Setup
        } else if matches!(
            authorization,
            Authorization::Authorized | Authorization::Provisional | Authorization::Ephemeral
        ) {
            if badge == Setting::Enabled {
                Permission::Enabled
            } else if badge == Setting::Disabled {
                Permission::Disabled
            } else {
                Permission::Unavailable
            }
        } else {
            Permission::Unavailable
        }
    }
    pub(crate) fn notification_permission() -> Result<Authorization, String> {
        settings().map(|(authorization, _)| authorization)
    }
    pub(crate) fn notification_request() -> Result<Authorization, String> {
        request_notification(settings, authorize)
    }
    fn request_notification(
        mut settings: impl FnMut() -> Result<(Authorization, Setting), String>,
        mut authorize: impl FnMut(Options) -> Result<(), String>,
    ) -> Result<Authorization, String> {
        // Never re-prompt an existing denial or change interactions disabled
        // independently in System Settings.
        let (authorization, _) = settings()?;
        if authorization == Authorization::NotDetermined {
            authorize(Options::Alert | Options::Sound | Options::Badge)?;
            Ok(settings()?.0)
        } else {
            Ok(authorization)
        }
    }
    pub(super) fn permission(explicit: bool) -> Result<Permission, String> {
        if !bundled() {
            return Ok(Permission::Unavailable);
        }
        check(explicit, settings, authorize)
    }
    fn check(
        explicit: bool,
        mut settings: impl FnMut() -> Result<(Authorization, Setting), String>,
        mut authorize: impl FnMut(Options) -> Result<(), String>,
    ) -> Result<Permission, String> {
        let (mut authorization, mut badge) = settings()?;
        if let Some(options) = options(authorization, badge, explicit) {
            authorize(options)?;
            (authorization, badge) = settings()?;
        }
        Ok(project(authorization, badge))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn banner_request_preserves_existing_choices_and_propagates_failures() {
            for auth in [
                Authorization::NotDetermined,
                Authorization::Denied,
                Authorization::Authorized,
                Authorization::Provisional,
                Authorization::Ephemeral,
            ] {
                for badge in [Setting::NotSupported, Setting::Disabled, Setting::Enabled] {
                    let mut reads = 0;
                    let mut requests = Vec::new();
                    let result = request_notification(
                        || {
                            reads += 1;
                            Ok((auth, badge))
                        },
                        |options| {
                            requests.push(options);
                            Ok(())
                        },
                    )
                    .unwrap();
                    assert_eq!(result, auth);
                    assert_eq!(
                        reads,
                        if auth == Authorization::NotDetermined {
                            2
                        } else {
                            1
                        }
                    );
                    assert_eq!(
                        requests,
                        if auth == Authorization::NotDetermined {
                            vec![Options::Alert | Options::Sound | Options::Badge]
                        } else {
                            vec![]
                        }
                    );
                }
            }
            assert!(request_notification(
                || Err("settings failed".into()),
                |_| panic!("unexpected request")
            )
            .is_err());
            assert!(request_notification(
                || Ok((Authorization::NotDetermined, Setting::NotSupported)),
                |_| Err("authorization failed".into())
            )
            .is_err());
            let mut reads = 0;
            assert!(request_notification(
                || {
                    reads += 1;
                    if reads == 2 {
                        Err("read failed".into())
                    } else {
                        Ok((Authorization::NotDetermined, Setting::NotSupported))
                    }
                },
                |_| Ok(())
            )
            .is_err());
        }
        #[test]
        fn authorization_matrix_preserves_choices_and_only_prompts_on_explicit_action() {
            for auth in [
                Authorization::NotDetermined,
                Authorization::Denied,
                Authorization::Authorized,
                Authorization::Provisional,
                Authorization::Ephemeral,
            ] {
                for badge in [Setting::NotSupported, Setting::Disabled, Setting::Enabled] {
                    for explicit in [false, true] {
                        let expected = if explicit && auth == Authorization::NotDetermined {
                            Some(Options::Alert | Options::Sound | Options::Badge)
                        } else if explicit
                            && auth == Authorization::Authorized
                            && badge == Setting::NotSupported
                        {
                            Some(Options::Badge)
                        } else {
                            None
                        };
                        let mut reads = 0;
                        let mut requests = Vec::new();
                        let permission = check(
                            explicit,
                            || {
                                reads += 1;
                                Ok(if reads == 1 {
                                    (auth, badge)
                                } else {
                                    (Authorization::Authorized, Setting::Enabled)
                                })
                            },
                            |options| {
                                requests.push(options);
                                Ok(())
                            },
                        )
                        .unwrap();
                        assert_eq!(requests, expected.into_iter().collect::<Vec<_>>());
                        assert_eq!(reads, if expected.is_some() { 2 } else { 1 });
                        assert_eq!(
                            permission,
                            if expected.is_some() {
                                Permission::Enabled
                            } else {
                                project(auth, badge)
                            }
                        );
                        assert_eq!(
                            project(auth, badge) == Permission::Enabled,
                            badge == Setting::Enabled
                                && matches!(
                                    auth,
                                    Authorization::Authorized
                                        | Authorization::Provisional
                                        | Authorization::Ephemeral
                                )
                        );
                    }
                }
            }
            assert_eq!(
                project(Authorization::Authorized, Setting::NotSupported),
                Permission::Setup
            );
            assert_eq!(
                project(Authorization::Authorized, Setting::Disabled),
                Permission::Disabled
            );
        }
        #[test]
        fn failed_explicit_setup_remains_recoverable_without_startup_mutation() {
            // Fail initial settings, authorization, then post-authorization settings.
            for failure in 0..3 {
                let mut reads = 0;
                let mut requests = 0;
                assert!(check(
                    true,
                    || {
                        reads += 1;
                        if (failure == 0 && reads == 1) || (failure == 2 && reads == 2) {
                            Err("settings failed".into())
                        } else {
                            Ok((Authorization::Authorized, Setting::NotSupported))
                        }
                    },
                    |_| {
                        requests += 1;
                        if failure == 1 {
                            Err("authorization failed".into())
                        } else {
                            Ok(())
                        }
                    }
                )
                .is_err());
                assert_eq!(requests, if failure == 0 { 0 } else { 1 });
                assert_eq!(
                    check(
                        false,
                        || Ok((Authorization::Authorized, Setting::NotSupported)),
                        |_| panic!("refresh must not repair permission")
                    )
                    .unwrap(),
                    Permission::Setup
                );
                let mut reads = 0;
                assert_eq!(
                    check(
                        true,
                        || {
                            reads += 1;
                            Ok((
                                Authorization::Authorized,
                                if reads == 1 {
                                    Setting::NotSupported
                                } else {
                                    Setting::Enabled
                                },
                            ))
                        },
                        |options| {
                            assert_eq!(options, Options::Badge);
                            Ok(())
                        }
                    )
                    .unwrap(),
                    Permission::Enabled
                );
                assert_eq!(reads, 2);
            }
        }
        #[test]
        fn no_prompt_on_startup_then_explicit_action_uses_fresh_settings() {
            assert_eq!(
                check(
                    false,
                    || Ok((Authorization::NotDetermined, Setting::NotSupported)),
                    |_| panic!("startup must not request permission")
                )
                .unwrap(),
                Permission::Default
            );
            let mut reads = 0;
            assert_eq!(
                check(
                    true,
                    || {
                        reads += 1;
                        Ok(if reads == 1 {
                            (Authorization::NotDetermined, Setting::NotSupported)
                        } else {
                            (Authorization::Denied, Setting::Disabled)
                        })
                    },
                    |options| {
                        assert_eq!(options, Options::Alert | Options::Sound | Options::Badge);
                        Ok(())
                    }
                )
                .unwrap(),
                Permission::Denied
            );
            assert_eq!(reads, 2);
        }
        #[test]
        fn unbundled_process_never_calls_notification_center() {
            assert!(!bundled());
            assert_eq!(permission(false).unwrap(), Permission::Unavailable);
            assert_eq!(permission(true).unwrap(), Permission::Unavailable);
            assert!(settings().is_err());
            assert!(authorize(Options::Badge).is_err());
        }
        #[test]
        fn bundle_requires_the_real_executable_layout() {
            assert!(bundle_layout(
                Path::new("/Applications/Buzz.app"),
                Path::new("/Applications/Buzz.app/Contents/MacOS/Buzz")
            ));
            for path in [
                "/Applications/Other.app/Contents/MacOS/Buzz",
                "/Applications/Buzz.app/Buzz",
                "/target/debug/Buzz",
            ] {
                assert!(!bundle_layout(
                    Path::new("/Applications/Buzz.app"),
                    Path::new(path)
                ));
            }
        }
    }
}
