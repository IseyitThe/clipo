//! The shutter click played after a capture.
//!
//! Sound: "camera-shutter-1-shot" from Woven SFX (assets.sfx.woven.video),
//! dedicated to the public domain under CC0 1.0 — no attribution required.
//! 44.1 kHz, 16-bit stereo, 279 ms.
//!
//! Windows' `PlaySound` has no per-play volume, and the device volume is the
//! user's, not ours. So the samples are scaled in memory and the scaled copy is
//! handed to `PlaySound` as a wave image.

use std::sync::Mutex;

use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

const SHUTTER: &[u8] = include_bytes!("../assets/sounds/shutter.wav");

/// The buffer currently handed to the player, with the volume it was built for.
static CURRENT: Mutex<Option<(u8, &'static [u8])>> = Mutex::new(None);
/// Older buffers, kept alive because `PlaySound` reads them asynchronously.
static KEEP: Mutex<Vec<&'static [u8]>> = Mutex::new(Vec::new());

pub fn play_shutter() {
    let (enabled, volume) = crate::state::with(|s| (s.settings.play_sound, s.settings.sound_volume));
    if !enabled || volume == 0 {
        return;
    }
    let Some(wave) = wave_for(volume) else { return };
    unsafe {
        // With SND_MEMORY the first parameter is a pointer to the wave bytes,
        // not a file name; the buffer must outlive the async playback.
        let _ = PlaySoundW(
            PCWSTR(wave.as_ptr() as *const u16),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

/// The waveform for a given volume, scaled once and cached.
fn wave_for(volume: u8) -> Option<&'static [u8]> {
    if volume >= 100 {
        return Some(SHUTTER);
    }
    let mut current = CURRENT.lock().ok()?;
    if let Some((cached_volume, data)) = *current {
        if cached_volume == volume {
            return Some(data);
        }
    }
    let scaled: &'static [u8] = Box::leak(scale(SHUTTER, volume).into_boxed_slice());
    *current = Some((volume, scaled));

    let mut keep = KEEP.lock().ok()?;
    keep.push(scaled);
    // A buffer is only built at play time and playback lasts 279 ms, so a few
    // entries back is already silent; six is plenty of room.
    while keep.len() > 6 {
        keep.remove(0);
    }
    Some(scaled)
}

/// Multiply every 16-bit sample by `volume / 100`, leaving the header intact.
fn scale(wave: &[u8], volume: u8) -> Vec<u8> {
    let mut out = wave.to_vec();
    let Some(data) = data_chunk(&out) else {
        return out;
    };
    let gain = volume as i32;
    let mut offset = data;
    while offset + 1 < out.len() {
        let sample = i16::from_le_bytes([out[offset], out[offset + 1]]) as i32;
        let scaled = (sample * gain / 100).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        out[offset..offset + 2].copy_from_slice(&scaled.to_le_bytes());
        offset += 2;
    }
    out
}

/// Offset of the `data` chunk payload in a RIFF/WAVE file.
fn data_chunk(wave: &[u8]) -> Option<usize> {
    if wave.len() < 44 || &wave[0..4] != b"RIFF" || &wave[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12;
    while offset + 8 <= wave.len() {
        let id = &wave[offset..offset + 4];
        let size = u32::from_le_bytes([
            wave[offset + 4],
            wave[offset + 5],
            wave[offset + 6],
            wave[offset + 7],
        ]) as usize;
        if id == b"data" {
            return Some(offset + 8);
        }
        // Chunks are word aligned.
        offset += 8 + size + (size & 1);
    }
    None
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_data_chunk() {
        let offset = data_chunk(SHUTTER).expect("data chunk");
        assert!(offset > 12 && offset < SHUTTER.len());
    }

    #[test]
    fn scaling_keeps_the_header_and_scales_the_samples() {
        let quiet = scale(SHUTTER, 50);
        assert_eq!(quiet.len(), SHUTTER.len());
        assert_eq!(&quiet[0..4], b"RIFF");
        assert_eq!(&quiet[8..12], b"WAVE");

        let start = data_chunk(&quiet).expect("data chunk");
        // Probe a sample in the middle of the payload; keep it 16-bit aligned.
        let probe = start + ((quiet.len() - start) / 2 & !1);
        let before = i16::from_le_bytes([SHUTTER[probe], SHUTTER[probe + 1]]) as i32;
        let after = i16::from_le_bytes([quiet[probe], quiet[probe + 1]]) as i32;
        assert_eq!(after, before * 50 / 100);
    }

    #[test]
    fn full_volume_leaves_the_file_untouched() {
        let loud = scale(SHUTTER, 100);
        assert_eq!(loud, SHUTTER);
    }
}