//! WASAPI audio capture for screen recordings.
//!
//! Devices are enumerated for the recording bar's selector. Each capture
//! stream is opened in shared mode with Windows' own resampler
//! (`AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM`), so every source hands back the
//! same format: 48 kHz, stereo, 16-bit PCM. The recorder mixes microphone and
//! system loopback samples into one track.

use std::ffi::c_void;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantClear, PropVariantToStringAlloc,
};
use windows::Win32::System::Com::*;
use windows::core::HSTRING;

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Microphone,
    SystemAudio,
}

impl Source {
    fn flow(self) -> EDataFlow {
        match self {
            Source::Microphone => eCapture,
            Source::SystemAudio => eRender,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceList {
    pub devices: Vec<DeviceInfo>,
    pub default_id: Option<String>,
}

fn enumerator() -> Result<IMMDeviceEnumerator, String> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .map_err(|e| format!("audio enumerator: {e}"))
}

unsafe fn take_pwstr(ptr: windows::core::PWSTR) -> String {
    let text = unsafe { ptr.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(ptr.0 as *const c_void)) };
    text
}

unsafe fn friendly_name(device: &IMMDevice) -> Option<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let mut prop = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let text = match PropVariantToStringAlloc(&prop) {
            Ok(ptr) => {
                let text = ptr.to_string().ok();
                CoTaskMemFree(Some(ptr.0 as *const c_void));
                text
            }
            Err(_) => None,
        };
        let _ = PropVariantClear(&mut prop);
        text.map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
    }
}

unsafe fn default_id(enumerator: &IMMDeviceEnumerator, flow: EDataFlow) -> Option<String> {
    unsafe {
        let device = enumerator.GetDefaultAudioEndpoint(flow, eConsole).ok()?;
        let ptr = device.GetId().ok()?;
        let text = take_pwstr(ptr);
        (!text.is_empty()).then_some(text)
    }
}

/// List active endpoints for the source, plus the system default's id.
pub fn devices(source: Source) -> DeviceList {
    let flow = source.flow();
    let Ok(enumerator) = enumerator() else {
        return DeviceList::default();
    };
    unsafe {
        let default_id = default_id(&enumerator, flow);
        let mut list = DeviceList {
            devices: Vec::new(),
            default_id,
        };
        let Ok(collection) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
            return list;
        };
        let count = collection.GetCount().unwrap_or(0);
        for index in 0..count {
            let Ok(device) = collection.Item(index) else {
                continue;
            };
            let Ok(id_ptr) = device.GetId() else {
                continue;
            };
            let id = take_pwstr(id_ptr);
            if id.is_empty() {
                continue;
            }
            let name = friendly_name(&device).unwrap_or_else(|| id.clone());
            list.devices.push(DeviceInfo { id, name });
        }
        list
    }
}

pub struct Capture {
    client: IAudioClient,
    capture: IAudioCaptureClient,
}

impl Capture {
    pub fn stop(&self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }

    /// Append every packet currently queued as stereo 48 kHz i16 samples.
    pub fn read(&mut self, out: &mut Vec<i16>) -> Result<(), String> {
        unsafe {
            loop {
                let next = self
                    .capture
                    .GetNextPacketSize()
                    .map_err(|e| format!("audio packet size: {e}"))?;
                if next == 0 {
                    return Ok(());
                }
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames: u32 = 0;
                let mut flags: u32 = 0;
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .map_err(|e| format!("audio get buffer: {e}"))?;
                let silent =
                    (flags as i32 & AUDCLNT_BUFFERFLAGS_SILENT.0) != 0 || data.is_null();
                if frames > 0 {
                    let samples = frames as usize * CHANNELS;
                    let start = out.len();
                    out.resize(start + samples, 0);
                    if !silent {
                        let src = data as *const i16;
                        std::ptr::copy_nonoverlapping(src, out.as_mut_ptr().add(start), samples);
                    }
                }
                self.capture
                    .ReleaseBuffer(frames)
                    .map_err(|e| format!("audio release buffer: {e}"))?;
            }
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Open a microphone or speaker-loopback stream in the recorder's common
/// 48 kHz stereo 16-bit format. An empty or unknown `device_id` uses the
/// Windows default endpoint for that direction. Passing an event switches
/// the stream to event-driven mode (`AUDCLNT_STREAMFLAGS_EVENTCALLBACK`);
/// without one the caller polls.
pub fn open_capture(
    source: Source,
    device_id: &str,
    event: Option<HANDLE>,
) -> Result<Capture, String> {
    unsafe {
        let enumerator = enumerator()?;
        let flow = source.flow();
        let mut device = None;
        if !device_id.trim().is_empty() {
            if let Ok(found) = enumerator.GetDevice(&HSTRING::from(device_id)) {
                device = Some(found);
            }
        }
        let device = match device {
            Some(d) => d,
            None => enumerator
                .GetDefaultAudioEndpoint(flow, eConsole)
                .map_err(|e| format!("audio default device: {e}"))?,
        };
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("audio activate: {e}"))?;

        let format = WAVEFORMATEX {
            wFormatTag: 1, // WAVE_FORMAT_PCM
            nChannels: CHANNELS as u16,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * CHANNELS as u32 * 2,
            nBlockAlign: (CHANNELS * 2) as u16,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if event.is_some() {
            flags |= AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
        }
        if source == Source::SystemAudio {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 10_000_000, 0, &format, None)
            .map_err(|e| format!("audio initialize: {e}"))?;
        if let Some(ev) = event {
            client
                .SetEventHandle(ev)
                .map_err(|e| format!("audio event handle: {e}"))?;
        }

        let capture: IAudioCaptureClient = client
            .GetService()
            .map_err(|e| format!("audio capture service: {e}"))?;
        client.Start().map_err(|e| format!("audio start: {e}"))?;
        Ok(Capture { client, capture })
    }
}
