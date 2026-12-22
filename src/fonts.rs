//! The UI typefaces: Outfit (SIL Open Font License), regular and semibold,
//! plus a Twemoji Mozilla flag subset for the language menu.
//!
//! All files are baked into the binary. DirectWrite has no API for fonts that
//! only live in memory, so they are also written to `%APPDATA%\clipo\fonts`
//! once (and again whenever the embedded bytes change) and loaded from there.

use std::path::PathBuf;

pub const FAMILY: &str = "Outfit";
pub const EMOJI_FAMILY: &str = "Twemoji Mozilla";

pub const REGULAR: &[u8] = include_bytes!("../assets/fonts/outfit-regular.ttf");
pub const SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/outfit-semibold.ttf");
pub const FLAGS: &[u8] = include_bytes!("../assets/fonts/twemoji-flags.ttf");

fn font_dir() -> PathBuf {
    let base = dirs::data_dir().unwrap_or_else(std::env::temp_dir);
    base.join("clipo").join("fonts")
}

/// Write the embedded fonts to disk when the file is missing or different.
/// Returns the paths, regular first.
pub fn ensure_on_disk() -> Vec<String> {
    let dir = font_dir();
    let _ = std::fs::create_dir_all(&dir);

    let mut paths = Vec::new();
    for (name, bytes) in [
        ("outfit-regular.ttf", REGULAR),
        ("outfit-semibold.ttf", SEMIBOLD),
        ("twemoji-flags.ttf", FLAGS),
    ] {
        let path = dir.join(name);
        let up_to_date = std::fs::read(&path)
            .map(|existing| existing == bytes)
            .unwrap_or(false);
        if !up_to_date {
            let _ = std::fs::write(&path, bytes);
        }
        paths.push(path.to_string_lossy().to_string());
    }
    paths
}
