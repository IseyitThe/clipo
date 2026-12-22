//! Screen capture through Windows Graphics Capture.
//!
//! WGC is used instead of desktop duplication because it handles hybrid-GPU
//! laptops (this one has Intel + AMD) and per-monitor DPI without us guessing
//! which adapter drives which output.

use std::time::{Duration, Instant};

use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ, D3D11_MAP_WRITE, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTPUT_DESC,
    IDXGIDevice, IDXGIFactory1, IDXGIOutput, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ,
    HMONITOR, MONITORINFO, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoGetActivationFactory, RoInitialize};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, HICON, ICONINFO,
};
use windows::core::{HSTRING, Interface, Result};

use crate::monitor::{Monitor, RectI};

/// One captured image, tightly packed BGRA, top-down, not premultiplied.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Frame {
    pub fn stride(&self) -> usize {
        self.width as usize * 4
    }
}

struct Ctx {
    device: ID3D11Device,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    rt_device: IDirect3DDevice,
    interop: IGraphicsCaptureItemInterop,
}

thread_local! {
    static CTX: std::cell::RefCell<Option<Ctx>> = const { std::cell::RefCell::new(None) };
}

/// Run one Windows Graphics Capture step and trace which one failed.
fn wgc_step<T>(step: &str, result: Result<T>) -> Result<T> {
    if let Err(error) = &result {
        crate::controller::trace(&format!("capture: wgc {step} failed: {error:?}"));
    }
    result
}

/// Run one Desktop Duplication setup step and trace which one failed.
fn dda_step<T>(step: &str, result: Result<T>) -> Result<T> {
    if let Err(error) = &result {
        crate::controller::trace(&format!("capture: dda {step} failed: {error:?}"));
    }
    result
}

/// Optional test override (`CLIPO_CAPTURE_BACKEND=dda|gdi`) so fallback
/// paths can be driven on machines where Windows Graphics Capture works.
fn forced_backend() -> Option<String> {
    std::env::var("CLIPO_CAPTURE_BACKEND")
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
}

fn create_ctx() -> Result<Ctx> {
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    let mut level = windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    let created: Result<()> = unsafe {
        D3D11CreateDevice(
            None,
            windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            Some(&mut level),
            Some(&mut context),
        )
    };
    wgc_step("D3D11CreateDevice(HARDWARE, VIDEO_SUPPORT)", created)?;
    let device = device.expect("d3d11 device");
    let context = context.expect("d3d11 context");
    // The same device feeds the Media Foundation sink writer; video support
    // and multithread protection are required for hardware encoders to use it.
    if let Ok(mt) = device.cast::<ID3D11Multithread>() {
        unsafe {
            let _ = mt.SetMultithreadProtected(true);
        }
    }

    let dxgi_device: IDXGIDevice = wgc_step("DXGI device", device.cast())?;
    let inspectable = wgc_step(
        "CreateDirect3D11DeviceFromDXGIDevice",
        unsafe {
            windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice(
                &dxgi_device,
            )
        },
    )?;
    let rt_device: IDirect3DDevice = wgc_step("WinRT Direct3D device cast", inspectable.cast())?;

    let interop: IGraphicsCaptureItemInterop = wgc_step(
        "GraphicsCaptureItem activation factory",
        unsafe {
            RoGetActivationFactory(&HSTRING::from(
                "Windows.Graphics.Capture.GraphicsCaptureItem",
            ))
        },
    )?;

    Ok(Ctx {
        device,
        context,
        rt_device,
        interop,
    })
}

/// Ask Windows Graphics Capture to skip its colored capture-in-progress
/// border. Only newer Windows 11 builds honor this; older builds return an
/// error and keep the system border.
fn prefer_borderless(session: &GraphicsCaptureSession) {
    let _ = session.SetIsBorderRequired(false);
}

fn with_ctx<T>(f: impl FnOnce(&Ctx) -> Result<T>) -> Result<T> {
    CTX.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = Some(create_ctx()?);
        }
        f(slot.as_ref().expect("capture context"))
    })
}

/// Capture a single monitor at its native resolution.
///
/// Windows Graphics Capture is tried first. If it cannot start (for example
/// on a VM, remote session or some Windows 10 builds that return E_FAIL),
/// try DXGI Desktop Duplication, then a plain GDI screen blit.
pub fn capture_monitor(monitor: &Monitor, include_cursor: bool) -> Result<Frame> {
    let forced = forced_backend();
    let forced = forced.as_deref();
    if !matches!(forced, Some("dda" | "gdi")) {
        match capture_monitor_wgc(monitor, include_cursor) {
            Ok(frame) => return Ok(frame),
            Err(_) => {
                crate::controller::trace("capture: wgc monitor capture failed");
            }
        }
    }
    if forced != Some("gdi") && !include_cursor {
        match capture_monitor_dda(monitor) {
            Ok(frame) => {
                crate::controller::trace("capture: using dxgi desktop duplication for screenshot");
                return Ok(frame);
            }
            Err(error) => {
                crate::controller::trace(&format!(
                    "capture: dxgi desktop duplication screenshot failed: {error:?}"
                ));
            }
        }
    }
    crate::controller::trace("capture: falling back to gdi screenshot");
    let mut stream = GdiStream::open_rect(monitor.rect, include_cursor)?;
    let mut bgra = Vec::new();
    stream.grab(&mut bgra)?;
    let (width, height) = stream.dimensions();
    Ok(Frame {
        width,
        height,
        bgra,
    })
}

fn capture_monitor_dda(monitor: &Monitor) -> Result<Frame> {
    let mut stream = DdaStream::open_hmon(monitor.hmon)?;
    let mut bgra = Vec::new();
    match stream.grab(&mut bgra)? {
        Some((width, height)) => Ok(Frame {
            width,
            height,
            bgra,
        }),
        None => Err(windows::Win32::Foundation::E_FAIL.into()),
    }
}

fn capture_monitor_wgc(monitor: &Monitor, include_cursor: bool) -> Result<Frame> {
    with_ctx(|ctx| unsafe {
        let item: GraphicsCaptureItem = wgc_step(
            "CreateForMonitor",
            ctx.interop.CreateForMonitor(monitor.hmon),
        )?;
        let size = wgc_step("GraphicsCaptureItem.Size", item.Size())?;

        let pool = wgc_step(
            "frame pool CreateFreeThreaded",
            Direct3D11CaptureFramePool::CreateFreeThreaded(
                &ctx.rt_device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                size,
            ),
        )?;
        let session = wgc_step(
            "CreateCaptureSession",
            pool.CreateCaptureSession(&item),
        )?;
        let _ = session.SetIsCursorCaptureEnabled(include_cursor);
        prefer_borderless(&session);
        wgc_step("StartCapture", session.StartCapture())?;

        let deadline = Instant::now() + Duration::from_millis(750);
        let mut last_error = None;
        let frame = loop {
            match pool.TryGetNextFrame() {
                Ok(frame) => break frame,
                Err(error) => {
                    if Instant::now() > deadline {
                        let error = last_error.unwrap_or(error);
                        crate::controller::trace(&format!(
                            "capture: wgc first frame failed (no frame in 750 ms): {error:?}"
                        ));
                        let _ = session.Close();
                        let _ = pool.Close();
                        return Err(error);
                    }
                    last_error = Some(error);
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        };

        let surface = wgc_step("first frame Surface", frame.Surface())?;
        // The WinRT surface is not a plain ID3D11Texture2D: the DXGI access
        // interface is the supported route.
        let access: windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess =
            wgc_step("first frame DXGI access", surface.cast())?;
        let texture: ID3D11Texture2D =
            wgc_step("first frame texture", access.GetInterface())?;

        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        let width = desc.Width;
        let height = desc.Height;

        desc.Usage = D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        desc.MipLevels = 1;
        desc.ArraySize = 1;

        let mut staging: Option<ID3D11Texture2D> = None;
        wgc_step(
            "first frame staging texture",
            ctx.device.CreateTexture2D(&desc, None, Some(&mut staging)),
        )?;
        let staging = staging.expect("staging texture");
        ctx.context.CopyResource(&staging, &texture);

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        wgc_step(
            "first frame staging map",
            ctx.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)),
        )?;

        let row_bytes = width as usize * 4;
        let mut bgra = Vec::with_capacity(row_bytes * height as usize);
        let src = mapped.pData as *const u8;
        for row in 0..height as usize {
            let row_ptr = src.add(row * mapped.RowPitch as usize);
            let slice = std::slice::from_raw_parts(row_ptr, row_bytes);
            bgra.extend_from_slice(slice);
        }
        ctx.context.Unmap(&staging, 0);

        let _ = frame.Close();
        let _ = session.Close();
        let _ = pool.Close();

        Ok(Frame {
            width,
            height,
            bgra,
        })
    })
}

/// GDI screen blit fallback for one monitor. It is slower and cannot see
/// hardware-protected content, but works on machines where Windows Graphics
/// Capture refuses to start.
pub struct GdiStream {
    screen: HDC,
    mem: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    origin: (i32, i32),
    width: u32,
    height: u32,
    include_cursor: bool,
}

impl GdiStream {
    pub fn open_hmon(hmon: HMONITOR, include_cursor: bool) -> Result<Self> {
        unsafe {
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(hmon, &mut info).as_bool() {
                return Err(windows::core::Error::from_thread());
            }
            let width = info.rcMonitor.right - info.rcMonitor.left;
            let height = info.rcMonitor.bottom - info.rcMonitor.top;
            Self::open_rect(
                RectI::new(info.rcMonitor.left, info.rcMonitor.top, width, height),
                include_cursor,
            )
        }
    }

    pub fn open_rect(rect: RectI, include_cursor: bool) -> Result<Self> {
        if rect.w <= 0 || rect.h <= 0 {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                return Err(windows::core::Error::from_thread());
            }
            let mem = CreateCompatibleDC(Some(screen));
            if mem.is_invalid() {
                let _ = ReleaseDC(None, screen);
                return Err(windows::core::Error::from_thread());
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: rect.w,
                    biHeight: -rect.h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bitmap = match CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bitmap) => bitmap,
                Err(error) => {
                    let _ = DeleteDC(mem);
                    let _ = ReleaseDC(None, screen);
                    return Err(error);
                }
            };
            if bits.is_null() {
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(mem);
                let _ = ReleaseDC(None, screen);
                return Err(windows::Win32::Foundation::E_FAIL.into());
            }
            let old = SelectObject(mem, bitmap.into());
            Ok(Self {
                screen,
                mem,
                bitmap,
                old,
                bits: bits as *mut u8,
                origin: (rect.x, rect.y),
                width: rect.w as u32,
                height: rect.h as u32,
                include_cursor,
            })
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Blit the monitor into `bgra` (top-down, opaque BGRA).
    pub fn grab(&mut self, bgra: &mut Vec<u8>) -> Result<Option<(u32, u32)>> {
        unsafe {
            BitBlt(
                self.mem,
                0,
                0,
                self.width as i32,
                self.height as i32,
                Some(self.screen),
                self.origin.0,
                self.origin.1,
                SRCCOPY | CAPTUREBLT,
            )?;
            if self.include_cursor {
                self.draw_cursor();
            }
            let len = self.width as usize * self.height as usize * 4;
            let slice = std::slice::from_raw_parts(self.bits, len);
            bgra.clear();
            bgra.extend_from_slice(slice);
            // GDI leaves the alpha byte zero; clipo frames are opaque.
            for px in bgra.chunks_exact_mut(4) {
                px[3] = 255;
            }
        }
        Ok(Some((self.width, self.height)))
    }

    unsafe fn draw_cursor(&self) {
        unsafe {
            let mut ci = CURSORINFO {
                cbSize: std::mem::size_of::<CURSORINFO>() as u32,
                ..Default::default()
            };
            if GetCursorInfo(&mut ci).is_err()
                || (ci.flags.0 & CURSOR_SHOWING.0) == 0
                || ci.hCursor.is_invalid()
            {
                return;
            }
            let mut icon = ICONINFO::default();
            if GetIconInfo(ci.hCursor.into(), &mut icon).is_err() {
                return;
            }
            let x = ci.ptScreenPos.x - self.origin.0 - icon.xHotspot as i32;
            let y = ci.ptScreenPos.y - self.origin.1 - icon.yHotspot as i32;
            let _ = DrawIconEx(
                self.mem,
                x,
                y,
                HICON(ci.hCursor.0),
                0,
                0,
                0,
                None,
                DI_NORMAL,
            );
            if !icon.hbmMask.is_invalid() {
                let _ = DeleteObject(icon.hbmMask.into());
            }
            if !icon.hbmColor.is_invalid() {
                let _ = DeleteObject(icon.hbmColor.into());
            }
        }
    }
}

impl Drop for GdiStream {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.mem, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.mem);
            let _ = ReleaseDC(None, self.screen);
        }
    }
}

/// DXGI Desktop Duplication stream: GPU frames from the monitor output that
/// owns `hmon`. Used when Windows Graphics Capture cannot create its item.
///
/// The pointer is not part of the duplicated desktop image, so callers skip
/// this path when the user wants the mouse cursor included.
pub struct DdaStream {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    hmon: HMONITOR,
    staging: Option<ID3D11Texture2D>,
    staged_size: (u32, u32),
    size: (u32, u32),
    seeded: bool,
}

unsafe fn find_dda_output(hmon: HMONITOR) -> Result<(windows::Win32::Graphics::Dxgi::IDXGIAdapter1, IDXGIOutput, DXGI_OUTPUT_DESC)> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut adapter_index = 0u32;
        loop {
            let adapter = match factory.EnumAdapters1(adapter_index) {
                Ok(adapter) => adapter,
                Err(_) => break,
            };
            adapter_index += 1;
            let mut output_index = 0u32;
            loop {
                let output = match adapter.EnumOutputs(output_index) {
                    Ok(output) => output,
                    Err(_) => break,
                };
                output_index += 1;
                let desc = output.GetDesc()?;
                if desc.AttachedToDesktop.as_bool()
                    && !hmon.0.is_null()
                    && desc.Monitor.0 == hmon.0
                {
                    return Ok((adapter, output, desc));
                }
            }
        }
        Err(windows::Win32::Foundation::E_FAIL.into())
    }
}

fn dda_acquire(duplication: &IDXGIOutputDuplication) -> Result<Option<IDXGIResource>> {
    let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
    let mut resource: Option<IDXGIResource> = None;
    match unsafe { duplication.AcquireNextFrame(0, &mut info, &mut resource) } {
        Ok(()) => Ok(resource),
        Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => Ok(None),
        Err(error) => Err(error),
    }
}

impl DdaStream {
    pub fn open_hmon(hmon: HMONITOR) -> Result<Self> {
        if hmon.0.is_null() {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }
        let (adapter, output, output_desc) =
            dda_step("find monitor output", unsafe { find_dda_output(hmon) })?;
        if output_desc.Rotation != DXGI_MODE_ROTATION_IDENTITY {
            crate::controller::trace("capture: dda skipped (rotated display)");
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        let mut level = windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        let created: Result<()> = unsafe {
            D3D11CreateDevice(
                Some(&*adapter),
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                Some(&mut context),
            )
        };
        dda_step("D3D11CreateDevice(output adapter)", created)?;
        let device = device.expect("d3d11 device");
        let context = context.expect("d3d11 context");
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }
        let output1: IDXGIOutput1 = dda_step("IDXGIOutput1 cast", output.cast())?;
        let duplication = dda_step("DuplicateOutput", unsafe { output1.DuplicateOutput(&device) })?;
        let dup_desc = unsafe { duplication.GetDesc() };
        let width = dup_desc.ModeDesc.Width;
        let height = dup_desc.ModeDesc.Height;
        if width == 0 || height == 0 {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }
        Ok(Self {
            device,
            context,
            duplication,
            hmon,
            staging: None,
            staged_size: (0, 0),
            size: (width, height),
            seeded: false,
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        self.size
    }

    pub fn d3d(&self) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
        Ok((self.device.clone(), self.context.clone()))
    }

    pub fn grab_gpu(&mut self, target: &ID3D11Texture2D) -> Result<Option<(u32, u32)>> {
        let Some(resource) = dda_acquire(&self.duplication)? else {
            if !self.seeded {
                let frame = self.seed_gpu(target)?;
                self.seeded = true;
                crate::controller::trace("capture: dda seeded first frame from gdi");
                return Ok(Some(frame));
            }
            return Ok(None);
        };
        let result = (|| -> Result<(u32, u32)> {
            let texture: ID3D11Texture2D = resource.cast()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { texture.GetDesc(&mut desc) };
            unsafe { self.context.CopyResource(target, &texture) };
            Ok((desc.Width, desc.Height))
        })();
        drop(resource);
        let released = unsafe { self.duplication.ReleaseFrame() };
        if let Err(error) = released {
            crate::controller::trace(&format!("capture: dda ReleaseFrame failed: {error:?}"));
        }
        let frame = result?;
        self.seeded = true;
        Ok(Some(frame))
    }

    /// Desktop Duplication delivers no frame while the screen is static, so
    /// seed the first GPU frame with a one-time GDI blit. Later changes keep
    /// arriving through the duplication stream.
    fn seed_gpu(&mut self, target: &ID3D11Texture2D) -> Result<(u32, u32)> {
        let mut gdi = GdiStream::open_hmon(self.hmon, false)?;
        let mut bgra = Vec::new();
        gdi.grab(&mut bgra)?;
        let (width, height) = gdi.dimensions();
        if (width, height) != self.size {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
        };
        let mut staging: Option<ID3D11Texture2D> = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut staging)) }?;
        let staging = staging.ok_or_else(windows::core::Error::from_thread)?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .Map(&staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))
        }?;
        let row_bytes = width as usize * 4;
        let src = mapped.pData as *mut u8;
        for row in 0..height as usize {
            let dst_row = unsafe { src.add(row * mapped.RowPitch as usize) };
            let src_row = &bgra[row * row_bytes..(row + 1) * row_bytes];
            unsafe {
                std::ptr::copy_nonoverlapping(src_row.as_ptr(), dst_row, row_bytes);
            }
        }
        unsafe {
            self.context.Unmap(&staging, 0);
            self.context.CopyResource(target, &staging);
        }
        Ok((width, height))
    }

    pub fn grab(&mut self, bgra: &mut Vec<u8>) -> Result<Option<(u32, u32)>> {
        let Some(resource) = dda_acquire(&self.duplication)? else {
            return Ok(None);
        };
        let result = (|| -> Result<(u32, u32)> {
            let texture: ID3D11Texture2D = resource.cast()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { texture.GetDesc(&mut desc) };
            let width = desc.Width;
            let height = desc.Height;
            if self.staging.is_none() || self.staged_size != (width, height) {
                desc.Usage = D3D11_USAGE_STAGING;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                desc.BindFlags = 0;
                desc.MiscFlags = 0;
                desc.MipLevels = 1;
                desc.ArraySize = 1;
                let mut created: Option<ID3D11Texture2D> = None;
                unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut created)) }?;
                self.staging = created;
                self.staged_size = (width, height);
            }
            let staging = self
                .staging
                .as_ref()
                .ok_or_else(windows::core::Error::from_thread)?;
            unsafe { self.context.CopyResource(staging, &texture) };
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe {
                self.context
                    .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            }?;
            let row_bytes = width as usize * 4;
            bgra.clear();
            bgra.reserve(row_bytes * height as usize);
            let src = mapped.pData as *const u8;
            for row in 0..height as usize {
                let row_ptr = unsafe { src.add(row * mapped.RowPitch as usize) };
                let slice = unsafe { std::slice::from_raw_parts(row_ptr, row_bytes) };
                bgra.extend_from_slice(slice);
            }
            unsafe {
                self.context.Unmap(staging, 0);
            }
            for px in bgra.chunks_exact_mut(4) {
                px[3] = 255;
            }
            Ok((width, height))
        })();
        drop(resource);
        let released = unsafe { self.duplication.ReleaseFrame() };
        if let Err(error) = released {
            crate::controller::trace(&format!("capture: dda ReleaseFrame failed: {error:?}"));
        }
        Ok(Some(result?))
    }
}

/// One live monitor stream for recording: Windows Graphics Capture when
/// available, then DXGI Desktop Duplication, otherwise the GDI blit fallback.
pub enum CaptureStream {
    Wgc(MonitorStream),
    Dda(DdaStream),
    Gdi(GdiStream),
}

impl CaptureStream {
    /// Open a stream that can deliver GPU textures (WGC or Desktop Duplication).
    pub fn open_gpu_hmon(hmon: HMONITOR, include_cursor: bool) -> Result<Self> {
        Self::open_inner(hmon, include_cursor, true)
    }

    pub fn open_hmon(hmon: HMONITOR, include_cursor: bool) -> Result<Self> {
        Self::open_inner(hmon, include_cursor, false)
    }

    fn open_inner(hmon: HMONITOR, include_cursor: bool, gpu_only: bool) -> Result<Self> {
        let forced = forced_backend();
        let forced = forced.as_deref();
        if !matches!(forced, Some("dda" | "gdi")) {
            match MonitorStream::open_hmon(hmon, include_cursor) {
                Ok(stream) => return Ok(Self::Wgc(stream)),
                Err(_) => {
                    if gpu_only {
                        crate::controller::trace(
                            "capture: wgc stream unavailable, trying dxgi desktop duplication",
                        );
                    } else {
                        crate::controller::trace("capture: wgc stream unavailable, trying gdi");
                    }
                }
            }
        }
        if gpu_only {
            if forced != Some("gdi") {
                if include_cursor {
                    crate::controller::trace(
                        "capture: dxgi desktop duplication skipped because cursor is included",
                    );
                } else {
                    match DdaStream::open_hmon(hmon) {
                        Ok(stream) => {
                            crate::controller::trace(
                                "capture: using dxgi desktop duplication stream",
                            );
                            return Ok(Self::Dda(stream));
                        }
                        Err(error) => {
                            crate::controller::trace(&format!(
                                "capture: dxgi desktop duplication unavailable: {error:?}"
                            ));
                        }
                    }
                }
            }
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }
        match GdiStream::open_hmon(hmon, include_cursor) {
            Ok(stream) => {
                crate::controller::trace("capture: using gdi recording stream");
                Ok(Self::Gdi(stream))
            }
            Err(gdi_error) => {
                crate::controller::trace(&format!(
                    "capture: gdi stream failed: {gdi_error:?}"
                ));
                Err(gdi_error)
            }
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Wgc(stream) => stream.dimensions(),
            Self::Dda(stream) => stream.dimensions(),
            Self::Gdi(stream) => stream.dimensions(),
        }
    }

    pub fn d3d(&self) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
        match self {
            Self::Wgc(stream) => stream.d3d(),
            Self::Dda(stream) => stream.d3d(),
            Self::Gdi(_) => Err(windows::Win32::Foundation::E_FAIL.into()),
        }
    }

    pub fn grab_gpu(&mut self, target: &ID3D11Texture2D) -> Result<Option<(u32, u32)>> {
        match self {
            Self::Wgc(stream) => stream.grab_gpu(target),
            Self::Dda(stream) => stream.grab_gpu(target),
            Self::Gdi(_) => Err(windows::Win32::Foundation::E_FAIL.into()),
        }
    }

    pub fn grab(&mut self, bgra: &mut Vec<u8>) -> Result<Option<(u32, u32)>> {
        match self {
            Self::Wgc(stream) => stream.grab(bgra),
            Self::Dda(stream) => stream.grab(bgra),
            Self::Gdi(stream) => stream.grab(bgra),
        }
    }
}

/// A live capture session for one monitor, used while recording.
///
/// The session and frame pool stay open between frames, so no new Windows
/// Graphics Capture session is created for every video frame. The staged
/// texture is reused until the frame size changes.
pub struct MonitorStream {
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    staging: Option<ID3D11Texture2D>,
    staged_size: (u32, u32),
    size: (u32, u32),
}

impl MonitorStream {
    pub fn open_hmon(
        hmon: windows::Win32::Graphics::Gdi::HMONITOR,
        include_cursor: bool,
    ) -> Result<Self> {
        with_ctx(|ctx| unsafe {
            let item: GraphicsCaptureItem =
                wgc_step("CreateForMonitor", ctx.interop.CreateForMonitor(hmon))?;
            let size = wgc_step("GraphicsCaptureItem.Size", item.Size())?;
            let pool = wgc_step(
                "frame pool CreateFreeThreaded",
                Direct3D11CaptureFramePool::CreateFreeThreaded(
                    &ctx.rt_device,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    2,
                    size,
                ),
            )?;
            let session =
                wgc_step("CreateCaptureSession", pool.CreateCaptureSession(&item))?;
            let _ = session.SetIsCursorCaptureEnabled(include_cursor);
            prefer_borderless(&session);
            wgc_step("StartCapture", session.StartCapture())?;
            Ok(Self {
                _item: item,
                pool,
                session,
                staging: None,
                staged_size: (0, 0),
                size: (size.Width as u32, size.Height as u32),
            })
        })
    }

    /// Native pixel size of the captured monitor.
    pub fn dimensions(&self) -> (u32, u32) {
        self.size
    }

    /// The Direct3D device and context that Windows Graphics Capture delivers
    /// frames on, so an encoder can consume the textures without a CPU copy.
    pub fn d3d(&self) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
        with_ctx(|ctx| Ok((ctx.device.clone(), ctx.context.clone())))
    }

    /// Copy the newest captured frame straight into `target` on the GPU.
    /// Returns `Ok(None)` when no new frame has arrived yet.
    pub fn grab_gpu(&mut self, target: &ID3D11Texture2D) -> Result<Option<(u32, u32)>> {
        let mut latest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            latest = Some(frame);
        }
        let Some(frame) = latest else {
            return Ok(None);
        };
        let surface = frame.Surface()?;
        let access: windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess =
            surface.cast()?;
        let (texture, width, height) = unsafe {
            let texture: ID3D11Texture2D = access.GetInterface()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            (texture, desc.Width, desc.Height)
        };
        with_ctx(|ctx| unsafe {
            ctx.context.CopyResource(target, &texture);
            Ok((width, height))
        })?;
        Ok(Some((width, height)))
    }

    /// Take the newest available frame, if any has arrived since the last call.
    /// Returns its `(width, height)` and fills `bgra` top-down. When no new
    /// frame is waiting this returns `Ok(None)` and leaves `bgra` unchanged.
    pub fn grab(&mut self, bgra: &mut Vec<u8>) -> Result<Option<(u32, u32)>> {
        // Drain the pool first and keep only the most recent frame, so a slow
        // encoder does not get a backlog of old frames.
        let mut latest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            latest = Some(frame);
        }
        let Some(frame) = latest else {
            return Ok(None);
        };
        let staging = &mut self.staging;
        let staged_size = &mut self.staged_size;
        with_ctx(|ctx| unsafe {
            let surface = frame.Surface()?;
            let access: windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess =
                surface.cast()?;
            let texture: ID3D11Texture2D = access.GetInterface()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            let width = desc.Width;
            let height = desc.Height;
            if staging.is_none() || *staged_size != (width, height) {
                desc.Usage = D3D11_USAGE_STAGING;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                desc.BindFlags = 0;
                desc.MiscFlags = 0;
                desc.MipLevels = 1;
                desc.ArraySize = 1;
                let mut created: Option<ID3D11Texture2D> = None;
                ctx.device.CreateTexture2D(&desc, None, Some(&mut created))?;
                *staging = created;
                *staged_size = (width, height);
            }
            let staging = staging.as_ref().ok_or_else(windows::core::Error::from_thread)?;
            ctx.context.CopyResource(staging, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let row_bytes = width as usize * 4;
            let total = row_bytes * height as usize;
            bgra.clear();
            bgra.reserve(total);
            let src = mapped.pData as *const u8;
            for row in 0..height as usize {
                let row_ptr = src.add(row * mapped.RowPitch as usize);
                let slice = std::slice::from_raw_parts(row_ptr, row_bytes);
                bgra.extend_from_slice(slice);
            }
            ctx.context.Unmap(staging, 0);
            Ok(Some((width, height)))
        })
    }
}

impl Drop for MonitorStream {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Copy a virtual-desktop rectangle out of already-captured monitor frames.
pub fn stitch(rect: &RectI, monitors: &[Monitor], frames: &[Frame]) -> Option<Frame> {
    if rect.w <= 0 || rect.h <= 0 {
        return None;
    }
    let mut out = Frame {
        width: rect.w as u32,
        height: rect.h as u32,
        bgra: vec![0u8; (rect.w * rect.h * 4) as usize],
    };
    let out_stride = out.stride();

    for (monitor, frame) in monitors.iter().zip(frames) {
        let Some(overlap) = intersect(&monitor.rect, rect) else {
            continue;
        };
        let src_x = overlap.x - monitor.rect.x;
        let src_y = overlap.y - monitor.rect.y;
        let dst_x = overlap.x - rect.x;
        let dst_y = overlap.y - rect.y;
        let bytes = overlap.w as usize * 4;

        for row in 0..overlap.h {
            let src_start = (src_y + row) as usize * frame.stride() + src_x as usize * 4;
            let dst_start = (dst_y + row) as usize * out_stride + dst_x as usize * 4;
            if src_start + bytes <= frame.bgra.len() && dst_start + bytes <= out.bgra.len() {
                out.bgra[dst_start..dst_start + bytes]
                    .copy_from_slice(&frame.bgra[src_start..src_start + bytes]);
            }
        }
    }
    Some(out)
}

pub fn intersect(a: &RectI, b: &RectI) -> Option<RectI> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    if right <= x || bottom <= y {
        None
    } else {
        Some(RectI::new(x, y, right - x, bottom - y))
    }
}