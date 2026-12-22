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
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoGetActivationFactory, RoInitialize};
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

fn create_ctx() -> Result<Ctx> {
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    let mut level = windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    unsafe {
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
        )?
    };
    let device = device.expect("d3d11 device");
    let context = context.expect("d3d11 context");
    // The same device feeds the Media Foundation sink writer; video support
    // and multithread protection are required for hardware encoders to use it.
    if let Ok(mt) = device.cast::<ID3D11Multithread>() {
        unsafe {
            let _ = mt.SetMultithreadProtected(true);
        }
    }

    let dxgi_device: IDXGIDevice = device.cast()?;
    let inspectable = unsafe {
        windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device)?
    };
    let rt_device: IDirect3DDevice = inspectable.cast()?;

    let interop: IGraphicsCaptureItemInterop = unsafe {
        RoGetActivationFactory(&HSTRING::from(
            "Windows.Graphics.Capture.GraphicsCaptureItem",
        ))?
    };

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
pub fn capture_monitor(monitor: &Monitor, include_cursor: bool) -> Result<Frame> {
    with_ctx(|ctx| unsafe {
        let item: GraphicsCaptureItem = ctx.interop.CreateForMonitor(monitor.hmon)?;
        let size = item.Size()?;

        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &ctx.rt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsCursorCaptureEnabled(include_cursor);
        prefer_borderless(&session);
        session.StartCapture()?;

        let deadline = Instant::now() + Duration::from_millis(750);
        let frame = loop {
            match pool.TryGetNextFrame() {
                Ok(frame) => break frame,
                Err(_) => {
                    if Instant::now() > deadline {
                        let _ = session.Close();
                        let _ = pool.Close();
                        return Err(windows::core::Error::from_thread());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        };

        let surface = frame.Surface()?;
        // The WinRT surface is not a plain ID3D11Texture2D: the DXGI access
        // interface is the supported route.
        let access: windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess =
            surface.cast()?;
        let texture: ID3D11Texture2D = access.GetInterface()?;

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
        ctx.device.CreateTexture2D(&desc, None, Some(&mut staging))?;
        let staging = staging.expect("staging texture");
        ctx.context.CopyResource(&staging, &texture);

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;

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
            let item: GraphicsCaptureItem = ctx.interop.CreateForMonitor(hmon)?;
            let size = item.Size()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &ctx.rt_device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                size,
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsCursorCaptureEnabled(include_cursor);
            prefer_borderless(&session);
            session.StartCapture()?;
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