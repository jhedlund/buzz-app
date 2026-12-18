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
        let label = badge_label(unread, label)?;
        let overlay = label.as_deref().map(overlay::render);
        window
            .set_overlay_icon(
                overlay
                    .as_deref()
                    .map(|rgba| tauri::image::Image::new(rgba, overlay::SIZE, overlay::SIZE)),
            )
            .map_err(|e| e.to_string())?;
        // A closed window leaves the taskbar, so the notification-area icon
        // carries the same badge.
        crate::tray::show_badge(
            window.app_handle(),
            label.as_deref(),
            overlay.as_deref(),
            overlay::SIZE,
        )
        .map_err(|e| e.to_string())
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
mod overlay {
    /// Windows shows overlays at 16px at 100% scaling; 32px stays sharp at 200%.
    pub(super) const SIZE: u32 = 32;
    const RED: [u8; 3] = [0xD1, 0x34, 0x38];
    /// 3x5 glyphs, one row per entry, high bit on the left.
    fn glyph(c: char) -> Option<[u8; 5]> {
        Some(match c {
            '0' => [7, 5, 5, 5, 7],
            '1' => [2, 6, 2, 2, 7],
            '2' => [7, 1, 7, 4, 7],
            '3' => [7, 1, 7, 1, 7],
            '4' => [5, 5, 7, 1, 1],
            '5' => [7, 4, 7, 1, 7],
            '6' => [7, 4, 7, 5, 7],
            '7' => [7, 1, 1, 1, 1],
            '8' => [7, 5, 7, 5, 7],
            '9' => [7, 5, 7, 1, 7],
            '+' => [0, 2, 7, 2, 0],
            _ => return None,
        })
    }

    pub(super) fn render(label: &str) -> Vec<u8> {
        let size = SIZE as usize;
        let mut rgba = vec![0u8; size * size * 4];
        // 4x4 supersampling keeps the disc edge smooth once Windows scales it.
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
        let glyphs: Vec<[u8; 5]> = label.chars().filter_map(glyph).collect();
        if glyphs.is_empty() {
            return rgba;
        }
        let scale = match glyphs.len() {
            1 => 4,
            2 => 3,
            _ => 2,
        };
        let width = (glyphs.len() * 4 - 1) * scale;
        let left = (size - width) / 2;
        let top = (size - 5 * scale) / 2;
        for (n, rows) in glyphs.iter().enumerate() {
            for (row, bits) in rows.iter().enumerate() {
                for col in 0..3 {
                    if bits & (4 >> col) == 0 {
                        continue;
                    }
                    for py in 0..scale {
                        for px in 0..scale {
                            let x = left + (n * 4 + col) * scale + px;
                            let y = top + row * scale + py;
                            let i = (y * size + x) * 4;
                            rgba[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
                        }
                    }
                }
            }
        }
        rgba
    }
}

#[cfg(test)]
mod tests {
    use super::{badge_label, overlay};

    fn white(rgba: &[u8]) -> Vec<(usize, usize)> {
        let size = overlay::SIZE as usize;
        rgba.chunks(4)
            .enumerate()
            .filter(|(_, p)| p == &[255, 255, 255, 255])
            .map(|(i, _)| (i % size, i / size))
            .collect()
    }

    #[test]
    fn overlay_draws_a_plain_disc_for_the_dot_and_keeps_counts_inside_it() {
        let size = overlay::SIZE as usize;
        let dot = overlay::render("•");
        assert_eq!(dot.len(), size * size * 4);
        assert!(white(&dot).is_empty());
        let centre = (size / 2 * size + size / 2) * 4;
        assert_eq!(dot[centre + 3], 255);
        assert_eq!(dot[3], 0, "corners stay transparent");
        let r = size as f32 / 2.0;
        for label in ["1", "8", "42", "99", "99+"] {
            let text = white(&overlay::render(label));
            assert!(!text.is_empty(), "{label} draws text");
            for (x, y) in text {
                let (dx, dy) = (x as f32 + 0.5 - r, y as f32 + 0.5 - r);
                assert!(
                    dx * dx + dy * dy < (r - 1.0) * (r - 1.0),
                    "{label} at {x},{y}"
                );
            }
        }
        assert_ne!(white(&overlay::render("42")), white(&overlay::render("24")));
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
