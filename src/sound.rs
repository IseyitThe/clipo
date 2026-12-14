//! The shutter click played after a capture.
//!
//! Sound: "camera-shutter-1-shot" from Woven SFX (assets.sfx.woven.video),
//! dedicated to the public domain under CC0 1.0 — no attribution required.
//! 44.1 kHz, 16-bit stereo, 279 ms.

use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

const SHUTTER: &[u8] = include_bytes!("../assets/sounds/shutter.wav");

/// Play the click without blocking. `SND_MEMORY` keeps the whole file in the
/// binary, so there is nothing to read from disk first and nothing to miss on
/// a cold start.
pub fn play_shutter() {
    if !crate::state::with(|s| s.settings.play_sound) {
        return;
    }
    unsafe {
        // PlaySoundW takes a PCWSTR for the file name in the normal case, but
        // with SND_MEMORY the same parameter is a pointer to the wave bytes.
        let _ = PlaySoundW(
            PCWSTR(SHUTTER.as_ptr() as *const u16),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}
