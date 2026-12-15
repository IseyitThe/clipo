//! Auto retention: removes screenshots clipo itself saved once they are older
//! than the configured number of days.
//!
//! Only files that follow the current file name pattern with one of the image
//! extensions clipo writes are considered, so unrelated files in the folder
//! are never touched.

use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::{state, storage};

/// Run one cleanup pass. Cheap enough to call at startup and after a capture.
pub fn sweep() {
    let (enabled, days, dir, pattern) = state::with(|s| {
        (
            s.settings.auto_delete,
            s.settings.retention_days.max(1),
            s.settings.output_dir(),
            s.settings.filename_pattern.clone(),
        )
    });
    if !enabled {
        return;
    }
    let Some(cutoff) = SystemTime::now().checked_sub(Duration::from_secs(days as u64 * 86_400))
    else {
        return;
    };

    let mut removed = false;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if !is_clipo_file(&path, &pattern) {
                continue;
            }
            let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else {
                continue;
            };
            if modified < cutoff && std::fs::remove_file(&path).is_ok() {
                removed = true;
            }
        }
    }

    // History should not point at files that are gone (deleted here or by
    // hand), so keep the list honest either way.
    state::with(|s| {
        let before = s.history.len();
        s.history.retain(|e| Path::new(&e.path).exists());
        if removed || s.history.len() != before {
            storage::save_history(&s.history);
        }
    });
}

/// True when `path` looks like a file clipo wrote with `pattern`: the current
/// name pattern for the stem and one of the image extensions clipo saves.
fn is_clipo_file(path: &Path, pattern: &str) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    if !matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "bmp"
    ) {
        return false;
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let p: Vec<char> = pattern.chars().collect();
    let s: Vec<char> = stem.chars().collect();
    matches_at(&p, &s)
}

/// Match a file stem against the name pattern. `{date}` is `YYYY-MM-DD`,
/// `{time}` is `HH-MM-SS`, `{datetime}` is both joined by `_`.
fn matches_at(pattern: &[char], stem: &[char]) -> bool {
    if pattern.is_empty() {
        return stem.is_empty();
    }
    let head: String = pattern.iter().take(10).collect();
    for (token, shape) in [
        ("{datetime}", "dddd-dd-dd_dd-dd-dd"),
        ("{date}", "dddd-dd-dd"),
        ("{time}", "dd-dd-dd"),
    ] {
        if head.starts_with(token) {
            let need = shape.chars().count();
            if stem.len() < need {
                return false;
            }
            for (want, got) in shape.chars().zip(stem.iter().take(need)) {
                let ok = if want == 'd' {
                    got.is_ascii_digit()
                } else {
                    *got == want
                };
                if !ok {
                    return false;
                }
            }
            return matches_at(&pattern[token.chars().count()..], &stem[need..]);
        }
    }
    if stem.first() == pattern.first() {
        matches_at(&pattern[1..], &stem[1..])
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(pattern: &str, stem: &str) -> bool {
        matches_at(
            &pattern.chars().collect::<Vec<_>>(),
            &stem.chars().collect::<Vec<_>>(),
        )
    }

    #[test]
    fn matches_the_three_built_in_patterns() {
        assert!(m("clipo_{date}_{time}", "clipo_2026-12-15_18-06-42"));
        assert!(m("Screenshot {date} {time}", "Screenshot 2026-12-15 18-06-42"));
        assert!(m("{date}_{time}", "2026-12-15_18-06-42"));
        assert!(m("clipo_{date}", "clipo_2026-12-15"));
    }

    #[test]
    fn rejects_other_names() {
        assert!(!m("clipo_{date}_{time}", "clipo_holiday.png"));
        assert!(!m("clipo_{date}_{time}", "notes_2026-12-15_18-06-42"));
        assert!(!m("{date}_{time}", "26-12-15_18-06-42"));
        assert!(!m("clipo_{date}_{time}", "clipo_2026-12-15_18-06-42_extra"));
    }
}
