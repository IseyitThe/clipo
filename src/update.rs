//! Silent self-update from the project's GitHub Releases.
//!
//! On startup, and then every few hours, a background thread asks GitHub for
//! the latest release. When its tag is newer than this build, the release's
//! `clipo.exe` asset is downloaded, swapped in beside the running exe and a
//! fresh copy is started. For an installed copy, the matching setup exe is
//! also run in silent mode to refresh `uninstall.exe` and the Apps & features
//! version. The new app waits for the old process to exit, takes the
//! single-instance mutex and shows an "Updated" toast.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::*;
use windows::core::{PCWSTR, w};

use crate::controller::trace;

pub const REPO_URL: &str = "https://github.com/alper-dev/clipo";
const API_HOST: &str = "api.github.com";
const API_PATH: &str = "/repos/alper-dev/clipo/releases/latest";
const ASSET_NAME: &str = "clipo.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(4);

/// Result of a manual "Check for updates", shown once as a toast.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Notice {
    UpToDate,
    Failed,
}

/// What the Settings page shows about the update checker.
#[derive(Clone, Copy, Debug, Default)]
pub struct Status {
    /// Unix seconds of the last finished check.
    pub last_check: Option<i64>,
    /// A check is running right now.
    pub checking: bool,
    /// The last finished check could not talk to GitHub.
    pub failed: bool,
}

static CHECKING: AtomicBool = AtomicBool::new(false);
static STATUS: OnceLock<Mutex<Status>> = OnceLock::new();
static NOTICE: OnceLock<Mutex<Option<Notice>>> = OnceLock::new();

fn status_slot() -> &'static Mutex<Status> {
    STATUS.get_or_init(|| Mutex::new(Status::default()))
}

fn notice_slot() -> &'static Mutex<Option<Notice>> {
    NOTICE.get_or_init(|| Mutex::new(None))
}

fn set_status(f: impl FnOnce(&mut Status)) {
    if let Ok(mut slot) = status_slot().lock() {
        f(&mut slot);
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Current update checker state, for the Settings page.
pub fn status() -> Status {
    status_slot().lock().map(|s| *s).unwrap_or_default()
}

/// Take the pending manual-check toast, if any.
pub fn take_notice() -> Option<Notice> {
    notice_slot().lock().ok().and_then(|mut s| s.take())
}

/// Start the background checker. It lives for the whole process and never
/// touches the UI itself; a successful update only posts the quit command.
pub fn start_background(controller: HWND) {
    let hwnd = controller.0 as isize;
    std::thread::spawn(move || {
        std::thread::sleep(FIRST_CHECK_DELAY);
        loop {
            if CHECKING.swap(true, Ordering::SeqCst) {
                std::thread::sleep(CHECK_EVERY);
                continue;
            }
            if perform_check(hwnd, false) {
                break;
            }
            std::thread::sleep(CHECK_EVERY);
        }
    });
}

/// Check for an update right now, from the Settings button. The outcome
/// arrives as a toast through the `UpdateChanged` command.
pub fn check_now(controller: HWND) {
    if CHECKING.swap(true, Ordering::SeqCst) {
        return;
    }
    set_status(|st| st.checking = true);
    let hwnd = controller.0 as isize;
    std::thread::spawn(move || {
        perform_check(hwnd, true);
    });
}

/// Runs one check. The caller has already claimed `CHECKING`.
fn perform_check(hwnd: isize, manual: bool) -> bool {
    set_status(|st| st.checking = true);
    let mut notice: Option<Notice> = None;
    let applied = check_and_apply(hwnd, &mut notice);
    let failed = matches!(notice, Some(Notice::Failed));
    set_status(|st| {
        st.checking = false;
        st.last_check = Some(now_secs());
        st.failed = failed;
    });
    CHECKING.store(false, Ordering::SeqCst);
    if manual {
        if let Some(n) = notice {
            if let Ok(mut slot) = notice_slot().lock() {
                *slot = Some(n);
            }
        }
    }
    // Let the UI repaint the Settings page (and show a manual-check toast).
    unsafe {
        let controller = HWND(hwnd as *mut core::ffi::c_void);
        let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
            Some(controller),
            crate::app::WM_CLIPO,
            WPARAM(crate::app::Command::UpdateChanged as usize),
            LPARAM(0),
        );
    }
    applied
}

/// One check: returns true when an update was installed and this process is
/// about to exit. `notice` is filled when a manual check wants to tell the
/// user what happened.
fn check_and_apply(hwnd: isize, notice: &mut Option<Notice>) -> bool {
    let Some(body) = http_get(API_HOST, API_PATH) else {
        trace("update: check failed (no response)");
        *notice = Some(Notice::Failed);
        return false;
    };
    if body.is_empty() {
        // GitHub answers 404 when the repository has no releases yet; that
        // simply means there is nothing newer to install.
        trace("update: no releases yet");
        *notice = Some(Notice::UpToDate);
        return false;
    }
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&body) else {
        trace("update: release JSON was not readable");
        *notice = Some(Notice::Failed);
        return false;
    };
    let Some(tag) = json.get("tag_name").and_then(|v| v.as_str()) else {
        trace("update: release has no tag");
        *notice = Some(Notice::Failed);
        return false;
    };
    if !is_newer(tag, env!("CARGO_PKG_VERSION")) {
        trace(&format!("update: up to date ({tag})"));
        *notice = Some(Notice::UpToDate);
        return false;
    }
    trace(&format!("update: found {tag}"));
    let Some(url) = asset_url(&json, tag) else {
        trace("update: release has no clipo.exe asset");
        *notice = Some(Notice::Failed);
        return false;
    };
    let Some((host, path)) = split_https(&url) else {
        trace(&format!("update: asset url not https: {url}"));
        *notice = Some(Notice::Failed);
        return false;
    };
    let Some(bytes) = http_get(&host, &path) else {
        trace("update: download failed");
        *notice = Some(Notice::Failed);
        return false;
    };
    if !looks_like_exe(&bytes) {
        trace(&format!("update: downloaded file is not an exe ({} bytes)", bytes.len()));
        *notice = Some(Notice::Failed);
        return false;
    }
    // Installed copies also refresh the uninstaller/Apps & features entry.
    // A missing or failed setup download must not block the app update.
    let setup_bytes = if is_installed_copy() {
        download_setup(&json, tag)
    } else {
        None
    };
    if !apply_update(&bytes, setup_bytes.as_deref(), hwnd) {
        trace("update: could not replace the exe");
        *notice = Some(Notice::Failed);
        return false;
    }
    trace(&format!("update: installed {tag}, restarting"));
    true
}

/// The download URL of the release's Windows exe asset.
fn asset_url(json: &serde_json::Value, _tag: &str) -> Option<String> {
    let assets = json.get("assets")?.as_array()?;
    let exact = assets
        .iter()
        .find(|a| a.get("name").and_then(|n| n.as_str()) == Some(ASSET_NAME));
    let pick = exact.or_else(|| {
        assets.iter().find(|a| {
            a.get("name")
                .and_then(|n| n.as_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(ASSET_NAME))
        })
    })?;
    pick.get("browser_download_url")?.as_str().map(str::to_string)
}

fn looks_like_exe(bytes: &[u8]) -> bool {
    bytes.len() >= 100_000 && bytes.first_chunk::<2>() == Some(b"MZ")
}

/// True when this process is running from the per-user install folder that
/// contains the uninstaller; portable copies are left alone.
fn is_installed_copy() -> bool {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return false;
    };
    let expected = PathBuf::from(local).join("Programs").join("clipo");
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    exe.parent().is_some_and(|dir| {
        dir.to_string_lossy()
            .eq_ignore_ascii_case(&expected.to_string_lossy())
    })
}

/// Download the release's setup exe, used to refresh the uninstaller.
fn download_setup(json: &serde_json::Value, tag: &str) -> Option<Vec<u8>> {
    let Some(url) = setup_asset_url(json, tag) else {
        trace("update: release has no setup asset; uninstaller not refreshed");
        return None;
    };
    let Some((host, path)) = split_https(&url) else {
        trace(&format!("update: setup url not https: {url}"));
        return None;
    };
    let Some(bytes) = http_get(&host, &path) else {
        trace("update: setup download failed");
        return None;
    };
    if !looks_like_exe(&bytes) {
        trace(&format!(
            "update: setup download is not an exe ({} bytes)",
            bytes.len()
        ));
        return None;
    }
    Some(bytes)
}

/// Run the downloaded setup in its silent uninstaller-refresh mode.
fn refresh_uninstaller(setup_bytes: &[u8]) -> bool {
    let temp = std::env::temp_dir().join(format!(
        "clipo-setup-update-{}.exe",
        std::process::id()
    ));
    if std::fs::write(&temp, setup_bytes).is_err() {
        return false;
    }
    let status = std::process::Command::new(&temp)
        .arg("--update-uninstaller")
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = std::fs::remove_file(&temp);
    status.is_ok_and(|s| s.success())
}

/// The release's setup exe, named `clipo-setup-<version>.exe`.
fn setup_asset_url(json: &serde_json::Value, tag: &str) -> Option<String> {
    let assets = json.get("assets")?.as_array()?;
    let version = tag.trim_start_matches(['v', 'V']);
    let expected = format!("clipo-setup-{version}.exe");
    fn name_of(a: &serde_json::Value) -> Option<&str> {
        a.get("name").and_then(|n| n.as_str())
    }
    let exact = assets
        .iter()
        .find(|a| name_of(a).is_some_and(|n| n.eq_ignore_ascii_case(&expected)));
    let fallback = assets.iter().find(|a| {
        name_of(a).is_some_and(|n| {
            let lower = n.to_ascii_lowercase();
            lower.starts_with("clipo-setup-") && lower.ends_with(".exe")
        })
    });
    exact
        .or(fallback)?
        .get("browser_download_url")?
        .as_str()
        .map(str::to_string)
}

/// Replace the running exe with `bytes`, start the new copy and ask the old
/// process to quit. On Windows a running exe can be renamed, so the old file
/// becomes `<exe>.old` and the new one takes its place. When given the setup
/// exe, the installed uninstaller and registry version are refreshed too.
fn apply_update(bytes: &[u8], setup_bytes: Option<&[u8]>, hwnd: isize) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(new_path) = sibling(&exe, ".new") else {
        return false;
    };
    let Some(old_path) = sibling(&exe, ".old") else {
        return false;
    };
    let _ = std::fs::remove_file(&new_path);
    if std::fs::write(&new_path, bytes).is_err() {
        return false;
    }
    let _ = std::fs::remove_file(&old_path);
    if std::fs::rename(&exe, &old_path).is_err() {
        let _ = std::fs::remove_file(&new_path);
        return false;
    }
    if std::fs::rename(&new_path, &exe).is_err() {
        let _ = std::fs::rename(&old_path, &exe);
        let _ = std::fs::remove_file(&new_path);
        return false;
    }
    let spawned = std::process::Command::new(&exe)
        .arg("--retry-mutex")
        .arg("--just-updated")
        .spawn();
    if spawned.is_err() {
        // Put the old exe back so a failed start cannot leave the user stuck.
        let _ = std::fs::remove_file(&exe);
        let _ = std::fs::rename(&old_path, &exe);
        return false;
    }
    if let Some(setup_bytes) = setup_bytes {
        if refresh_uninstaller(setup_bytes) {
            trace("update: uninstaller refreshed");
        } else {
            trace("update: uninstaller refresh failed");
        }
    }
    // Post Quit to the controller window; it closes windows and leaves the
    // loop, releasing the single-instance mutex for the new process.
    unsafe {
        let controller = HWND(hwnd as *mut core::ffi::c_void);
        let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
            Some(controller),
            crate::app::WM_CLIPO,
            windows::Win32::Foundation::WPARAM(crate::app::Command::Quit as usize),
            windows::Win32::Foundation::LPARAM(0),
        );
    }
    true
}

/// Path of the exe with an extra suffix on its file name: `clipo.exe` ->
/// `clipo.exe.new`.
fn sibling(exe: &std::path::Path, suffix: &str) -> Option<std::path::PathBuf> {
    let name = exe.file_name()?.to_string_lossy();
    Some(exe.with_file_name(format!("{name}{suffix}")))
}

/// Remove leftovers from an earlier update (`<exe>.old`, `<exe>.new`).
pub fn clean_leftovers() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    for suffix in [".old", ".new"] {
        if let Some(path) = sibling(&exe, suffix) {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn split_https(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    if host.is_empty() {
        return None;
    }
    Some((host.to_string(), format!("/{path}")))
}

/// A small semver-style comparison: `v0.2.0` is newer than `0.1.0`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    parse_version(latest) > parse_version(current)
}

fn parse_version(text: &str) -> (u32, u32, u32) {
    let trimmed = text.trim().trim_start_matches(['v', 'V']);
    // Stop at a pre-release suffix so `1.0.0-beta` reads as `1.0.0`.
    let core = trimmed.split(['-', '+']).next().unwrap_or(trimmed);
    let mut parts = core.split('.').map(|p| {
        let digits: String = p.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse::<u32>().unwrap_or(0)
    });
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

/// HTTP GET over WinHTTP with automatic proxy detection and system TLS.
fn http_get(host: &str, path: &str) -> Option<Vec<u8>> {
    unsafe {
        let session = WinHttpOpen(
            w!("clipo-updater"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return None;
        }
        let result = http_get_inner(session, host, path);
        let _ = WinHttpCloseHandle(session);
        result
    }
}

unsafe fn http_get_inner(
    session: *mut core::ffi::c_void,
    host: &str,
    path: &str,
) -> Option<Vec<u8>> {
    unsafe {
        let host_w = windows::core::HSTRING::from(host);
        let path_w = windows::core::HSTRING::from(path);
        let connect = WinHttpConnect(session, &host_w, 443, 0);
        if connect.is_null() {
            return None;
        }
        let request = WinHttpOpenRequest(
            connect,
            w!("GET"),
            &path_w,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if request.is_null() {
            let _ = WinHttpCloseHandle(connect);
            return None;
        }
        let outcome = (|| {
            WinHttpSendRequest(request, None, None, 0, 0, 0).ok()?;
            WinHttpReceiveResponse(request, std::ptr::null_mut()).ok()?;
            let mut status = 0u32;
            let mut len = std::mem::size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                request,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut core::ffi::c_void),
                &mut len,
                std::ptr::null_mut(),
            )
            .ok()?;
            if status != 200 {
                if status == 404 {
                    return Some(Vec::new());
                }
                return None;
            }
            let mut body = Vec::new();
            let mut buf = [0u8; 16 * 1024];
            loop {
                let mut read = 0u32;
                WinHttpReadData(
                    request,
                    buf.as_mut_ptr() as *mut core::ffi::c_void,
                    buf.len() as u32,
                    &mut read,
                )
                .ok()?;
                if read == 0 {
                    break;
                }
                body.extend_from_slice(&buf[..read as usize]);
            }
            Some(body)
        })();
        let _ = WinHttpCloseHandle(request);
        let _ = WinHttpCloseHandle(connect);
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_versions_are_detected() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(is_newer("v0.1.1", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }

    #[test]
    fn asset_url_picks_clipo_exe() {
        let json: serde_json::Value = serde_json::from_str(
            r#"{"tag_name":"v0.2.0","assets":[
                {"name":"notes.txt","browser_download_url":"https://example.com/notes.txt"},
                {"name":"clipo.exe","browser_download_url":"https://example.com/clipo.exe"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            asset_url(&json, "v0.2.0").as_deref(),
            Some("https://example.com/clipo.exe")
        );
    }

    #[test]
    fn setup_asset_url_picks_the_release_setup() {
        let json: serde_json::Value = serde_json::from_str(
            r#"{"tag_name":"v0.2.0","assets":[
                {"name":"clipo.exe","browser_download_url":"https://example.com/clipo.exe"},
                {"name":"clipo-setup-0.2.0.exe","browser_download_url":"https://example.com/setup.exe"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            setup_asset_url(&json, "v0.2.0").as_deref(),
            Some("https://example.com/setup.exe")
        );
        let missing: serde_json::Value = serde_json::from_str(
            r#"{"tag_name":"v0.2.0","assets":[
                {"name":"clipo.exe","browser_download_url":"https://example.com/clipo.exe"}
            ]}"#,
        )
        .unwrap();
        assert!(setup_asset_url(&missing, "v0.2.0").is_none());
    }

    #[test]
    fn https_urls_split_into_host_and_path() {
        let (host, path) = split_https("https://github.com/x/y/clipo.exe").unwrap();
        assert_eq!(host, "github.com");
        assert_eq!(path, "/x/y/clipo.exe");
        assert!(split_https("http://example.com").is_none());
    }
}
