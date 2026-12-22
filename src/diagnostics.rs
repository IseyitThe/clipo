//! Diagnostic trace log (`%TEMP%\clipo-trace.log`).
//!
//! Each launch appends a short session header with the app version, OS,
//! essential hardware (CPU, memory, GPU, displays) and a few environment
//! flags useful for capture bugs. Every line carries a timestamp and writes
//! are serialized so worker threads cannot interleave partial lines.

use std::ffi::c_void;
use std::io::Write;
use std::mem::size_of;
use std::sync::Mutex;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
};
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::SystemInformation::{
    GlobalMemoryStatusEx, GetNativeSystemInfo, GetLocalTime, MEMORYSTATUSEX, SYSTEM_INFO,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
use windows::core::PCWSTR;

static LOG_LOCK: Mutex<()> = Mutex::new(());

const RULE: &str =
    "--------------------------------------------------------------------------------";

fn trace_path() -> std::path::PathBuf {
    std::env::temp_dir().join("clipo-trace.log")
}

fn append(text: &str) {
    let path = trace_path();
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(text.as_bytes());
    }
}

fn clock() -> (u16, u16, u16, u16) {
    let st = unsafe { GetLocalTime() };
    (
        st.wHour as u16,
        st.wMinute as u16,
        st.wSecond as u16,
        st.wMilliseconds as u16,
    )
}

/// Append one timestamped line to the trace log.
pub fn log(msg: &str) {
    let (h, m, s, ms) = clock();
    let line = format!("[{h:02}:{m:02}:{s:02}.{ms:03}] {msg}\n");
    let _guard = LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    append(&line);
}

/// Start a new session block in the log with the hardware/environment header.
pub fn start_session() {
    let st = unsafe { GetLocalTime() };
    let stamp = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    );
    let arch = arch_label();

    let mut out = String::new();
    out.push_str("================================================================================\n");
    out.push_str(&format!(
        "clipo {} | {} | {}\n",
        env!("CARGO_PKG_VERSION"),
        stamp,
        arch
    ));
    out.push_str(RULE);
    out.push('\n');
    out.push_str("system\n");
    push_field(&mut out, "os", &os_summary());
    push_field(&mut out, "cpu", &cpu_summary());
    push_field(&mut out, "memory", &memory_summary());
    let gpus = gpu_summary();
    push_field(&mut out, "gpu", gpus.first().map(String::as_str).unwrap_or("unknown"));
    for gpu in gpus.iter().skip(1) {
        out.push_str(&format!("{:11}{gpu}\n", ""));
    }
    for (i, line) in display_summary().into_iter().enumerate() {
        if i == 0 {
            push_field(&mut out, "display", &line);
        } else {
            out.push_str(&format!("{:>11}{line}\n", ""));
        }
    }
    push_field(&mut out, "session", &session_summary());
    out.push_str(RULE);
    out.push('\n');

    let _guard = LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Keep one previous log when the file gets large, so a fresh report starts tidy.
    if let Ok(meta) = std::fs::metadata(trace_path()) {
        if meta.len() > 900_000 {
            let old = std::env::temp_dir().join("clipo-trace.prev.log");
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(trace_path(), old);
        }
    }
    append(&out);
}

fn push_field(out: &mut String, name: &str, value: &str) {
    out.push_str(&format!("  {name:<8} {value}\n"));
}

fn arch_label() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "x86",
        other => other,
    }
}

fn reg_string(subkey: &str, value: &str) -> Option<String> {
    let sub: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
    let val: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut size = 0u32;
        let status = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(sub.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        );
        if status.0 != 0 || size == 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        let status = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(sub.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        );
        if status.0 != 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

fn reg_dword(subkey: &str, value: &str) -> Option<u32> {
    let sub: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
    let val: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut data = 0u32;
        let mut size = size_of::<u32>() as u32;
        let status = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(sub.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut size),
        );
        (status.0 == 0).then_some(data)
    }
}

fn os_summary() -> String {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let mut product = reg_string(KEY, "ProductName").unwrap_or_else(|| "Windows".into());
    let build_text = reg_string(KEY, "CurrentBuildNumber")
        .or_else(|| reg_string(KEY, "CurrentBuild"))
        .unwrap_or_else(|| "?".into());
    let build = build_text.parse::<u32>().unwrap_or(0);
    if build >= 22000 && product.contains("Windows 10") {
        product = product.replace("Windows 10", "Windows 11");
    }
    let display = reg_string(KEY, "DisplayVersion")
        .or_else(|| reg_string(KEY, "ReleaseId"))
        .unwrap_or_default();
    let major = reg_dword(KEY, "CurrentMajorVersionNumber").unwrap_or(10);
    let minor = reg_dword(KEY, "CurrentMinorVersionNumber").unwrap_or(0);
    let ubr = reg_dword(KEY, "UBR").unwrap_or(0);
    let edition = if display.trim().is_empty() {
        String::new()
    } else {
        format!(" {}", display.trim())
    };
    let ubr_part = if ubr > 0 {
        format!(".{ubr}")
    } else {
        String::new()
    };
    format!(
        "{}{} ({}.{}.{}{}) {}",
        product.trim(),
        edition,
        major,
        minor,
        build_text,
        ubr_part,
        arch_label()
    )
}

fn cpu_summary() -> String {
    const KEY: &str = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    let model = reg_string(KEY, "ProcessorNameString")
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into());
    let mut info = SYSTEM_INFO::default();
    unsafe { GetNativeSystemInfo(&mut info) };
    let threads = info.dwNumberOfProcessors.max(1);
    format!("{model} ({threads} logical)")
}

fn memory_summary() -> String {
    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() {
        let gb = mem.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0);
        format!("{gb:.1} GB")
    } else {
        "unknown".into()
    }
}

fn gpu_summary() -> Vec<String> {
    let mut lines = Vec::new();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return lines;
        };
        for index in 0..8u32 {
            let Ok(adapter) = factory.EnumAdapters1(index) else {
                break;
            };
            let Ok(desc) = adapter.GetDesc1() else {
                continue;
            };
            let end = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..end]);
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let memory_mb = desc.DedicatedVideoMemory / (1024 * 1024);
            let mut line = format!(
                "{name} ({memory_mb} MB) [{:#06X}:{:#06X}]",
                desc.VendorId, desc.DeviceId
            );
            if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                line.push_str(" software");
            }
            lines.push(line);
        }
    }
    lines
}

fn display_summary() -> Vec<String> {
    let monitors = crate::monitor::enumerate();
    if monitors.is_empty() {
        return vec!["unknown".into()];
    }
    let mut lines = Vec::with_capacity(monitors.len());
    for (index, m) in monitors.iter().enumerate() {
        let scale = (m.dpi as f32 / 96.0 * 100.0).round() as u32;
        let mut line = format!(
            "{}: {}x{} @ {} DPI ({}%), work {}x{} at ({}, {})",
            index + 1,
            m.rect.w,
            m.rect.h,
            m.dpi,
            scale,
            m.work.w,
            m.work.h,
            m.rect.x,
            m.rect.y
        );
        if m.primary {
            line.push_str(" primary");
        }
        lines.push(line);
    }
    if lines.len() == 1 {
        lines[0] = format!("1 monitor, {}", lines[0].trim_start_matches("1: "));
    } else {
        lines.insert(0, format!("{} monitors", lines.len()));
    }
    lines
}

fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

fn session_summary() -> String {
    let remote = unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0;
    let elevated = is_elevated();
    format!(
        "remote={}, elevated={}",
        if remote { "yes" } else { "no" },
        if elevated { "yes" } else { "no" }
    )
}
