//! Handing a file to the shell: open it, or show it in Explorer.

use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::HSTRING;

/// Open the file with whatever the user has associated with it.
pub fn open(path: &str) {
    if !std::path::Path::new(path).exists() {
        return;
    }
    unsafe {
        ShellExecuteW(
            None,
            &HSTRING::from("open"),
            &HSTRING::from(path),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

/// Open a URL with the default browser.
pub fn open_url(url: &str) {
    unsafe {
        ShellExecuteW(
            None,
            &HSTRING::from("open"),
            &HSTRING::from(url),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

/// Open the containing folder with the file selected.
pub fn reveal(path: &str) {
    if !std::path::Path::new(path).exists() {
        return;
    }
    unsafe {
        ShellExecuteW(
            None,
            &HSTRING::from("open"),
            &HSTRING::from("explorer.exe"),
            &HSTRING::from(format!("/select,\"{path}\"")),
            None,
            SW_SHOWNORMAL,
        );
    }
}
