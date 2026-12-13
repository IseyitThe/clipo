//! Clipboard, written by hand so we control the formats exactly:
//! `CF_DIBV5` for maximum app compatibility and a registered `PNG` format for
//! apps that prefer lossless alpha.

use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::core::{HSTRING, Result, w};

use crate::capture::Frame;

const CF_DIBV5: u32 = 17;

fn alloc_and_copy(bytes: &[u8]) -> Option<HANDLE> {
    unsafe {
        let handle = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).ok()?;
        let ptr = GlobalLock(handle);
        if ptr.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        let _ = GlobalUnlock(handle);
        Some(HANDLE(handle.0))
    }
}

/// BITMAPV5HEADER + top-down BGRA pixels.
fn dibv5_bytes(frame: &Frame) -> Vec<u8> {
    const HEADER: usize = 124;
    let pixel_bytes = (frame.width as usize) * (frame.height as usize) * 4;
    let mut out = vec![0u8; HEADER + pixel_bytes];

    let put = |out: &mut [u8], at: usize, value: u32| {
        out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    let put_i32 = |out: &mut [u8], at: usize, value: i32| {
        out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };

    put(&mut out, 0, HEADER as u32); // bV5Size
    put_i32(&mut out, 4, frame.width as i32); // bV5Width
    put_i32(&mut out, 8, -(frame.height as i32)); // bV5Height, negative = top-down
    out[12..14].copy_from_slice(&1u16.to_le_bytes()); // bV5Planes
    out[14..16].copy_from_slice(&32u16.to_le_bytes()); // bV5BitCount
    put(&mut out, 16, 3); // bV5Compression = BI_BITFIELDS
    put(&mut out, 20, pixel_bytes as u32); // bV5SizeImage
    put_i32(&mut out, 24, 2835); // bV5XPelsPerMeter
    put_i32(&mut out, 28, 2835); // bV5YPelsPerMeter
    put(&mut out, 32, 0); // bV5ClrUsed
    put(&mut out, 36, 0); // bV5ClrImportant
    put(&mut out, 40, 0x00FF_0000); // red mask
    put(&mut out, 44, 0x0000_FF00); // green mask
    put(&mut out, 48, 0x0000_00FF); // blue mask
    put(&mut out, 52, 0xFF00_0000); // alpha mask
    put(&mut out, 56, 0x7352_4742); // bV5CSType = 'BGRs'
    put(&mut out, 108, 4); // bV5GammaRed (LCS_GM_IMAGES)

    out[HEADER..].copy_from_slice(&frame.bgra);
    out
}

pub fn copy_image(frame: &Frame) -> Result<()> {
    let dib = dibv5_bytes(frame);
    let png = crate::encode::png_bytes(frame);

    unsafe {
        OpenClipboard(Some(HWND::default()))?;
        let result = (|| -> Result<()> {
            EmptyClipboard()?;
            if let Some(handle) = alloc_and_copy(&dib) {
                SetClipboardData(CF_DIBV5, Some(handle))?;
            }
            let format = RegisterClipboardFormatW(w!("PNG"));
            if format != 0 {
                if let Some(handle) = alloc_and_copy(&png) {
                    SetClipboardData(format, Some(handle))?;
                }
            }
            let _: HSTRING = HSTRING::new();
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}
