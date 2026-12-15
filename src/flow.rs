//! The user-visible actions: capture, then copy and/or save.

use std::path::PathBuf;

use crate::capture::{self, Frame};
use crate::{clipboard, encode, i18n, monitor, state, storage};

/// Capture the monitor under the cursor and deliver it.
pub fn capture_fullscreen() {
    let Ok(cursor) = cursor_pos() else { return };
    let Some(mon) = monitor::at_point(cursor.0, cursor.1) else {
        return;
    };
    let include_cursor = state::with(|s| s.settings.include_cursor);
    let frame = match capture::capture_monitor(&mon, include_cursor) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("[clipo] capture failed: {e:?}");
            crate::toast::show(
                crate::toast::Kind::Error,
                &i18n::t("toast.capture_failed"),
                None,
            );
            return;
        }
    };
    deliver(&frame, "full");
}

/// Area capture through the frozen-screen selector.
pub fn capture_area() {
    if let Some(frame) = crate::overlay::select_area() {
        deliver(&frame, "area");
    }
}

/// Capture an already-selected rectangle of the virtual desktop.
pub fn deliver_region(rect: monitor::RectI) {
    let monitors = monitor::enumerate();
    let include_cursor = state::with(|s| s.settings.include_cursor);
    if let Some(frame) = capture::capture_region(rect, &monitors, include_cursor) {
        deliver(&frame, "area");
    }
}

/// Copy and/or save according to settings, then update history.
pub fn deliver(frame: &Frame, _tag: &str) {
    // The click belongs to the moment of capture, not to the copy/save work.
    crate::sound::play_shutter();

    let (copy, save, limit) = state::with(|s| {
        (
            s.settings.copy_to_clipboard,
            s.settings.save_to_file,
            s.settings.history_limit as usize,
        )
    });

    let mut copied = false;
    if copy {
        match clipboard::copy_image(frame) {
            Ok(()) => copied = true,
            Err(e) => {
                eprintln!("[clipo] clipboard failed: {e:?}");
                crate::toast::show(crate::toast::Kind::Error, &i18n::t("toast.copy_failed"), None);
            }
        }
    }

    let mut saved_path: Option<PathBuf> = None;
    if save {
        let (path, name) = state::with(|s| {
            let stamp = storage::chrono_like::Stamp::now();
            let name = s.settings.file_name(stamp.clone());
            let path: PathBuf = s.settings.output_dir().join(&name);
            (path, name)
        });
        let (format, quality) = state::with(|s| (s.settings.image_format, s.settings.jpeg_quality));
        match encode::save(frame, &path, format, quality) {
            Ok(()) => {}
            Err(e) => {
                eprintln!("[clipo] save failed: {e:?}");
                crate::toast::show(crate::toast::Kind::Error, &i18n::t("toast.save_failed"), None);
            }
        }
        if path.exists() {
            let entry = storage::HistoryEntry {
                created: storage::chrono_like::Stamp::now().unix,
                path: path.to_string_lossy().to_string(),
                width: frame.width,
                height: frame.height,
                size_bytes: std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                kind: storage::HistoryKind::Screenshot,
            };
            state::with(|s| {
                s.history.push_front(entry);
                while s.history.len() > limit {
                    s.history.pop_back();
                }
                storage::save_history(&s.history);
            });
            // Auto retention runs right after a save, so the folder never
            // keeps more than the configured number of days.
            crate::retention::sweep();
            let _ = name;
            saved_path = Some(path);
        }
    }

    // One toast for the outcome, whichever combination is enabled. A failure
    // already reported itself above, so it is not repeated here.
    let detail = saved_path.as_ref().and_then(|path| {
        path.file_name()
            .map(|n| n.to_string_lossy().to_string())
    });
    match (copied, saved_path.is_some()) {
        (true, _) => crate::toast::show(
            crate::toast::Kind::Success,
            &i18n::t("toast.copied"),
            detail.as_deref(),
        ),
        (false, true) => crate::toast::show(
            crate::toast::Kind::Success,
            &i18n::t("toast.saved_title"),
            detail.as_deref(),
        ),
        (false, false) => {
            // Both destinations are off, so say that instead of doing nothing
            // silently. If one of them was on, it failed and already spoke.
            if !copy && !save {
                crate::toast::show(
                    crate::toast::Kind::Info,
                    &i18n::t("toast.nowhere"),
                    Some(&i18n::t("toast.nowhere_hint")),
                );
            }
        }
    }
}

fn cursor_pos() -> windows::core::Result<(i32, i32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt)? };
    Ok((pt.x, pt.y))
}

/// Human message for the tray balloon / future toast.
#[allow(dead_code)]
pub fn copied_message() -> String {
    i18n::t("toast.copied")
}
