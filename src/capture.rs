//! Screen capture through Windows Graphics Capture.
//!
//! WGC is used instead of desktop duplication because it handles hybrid-GPU
//! laptops (this one has Intel + AMD) and per-monitor DPI without us guessing
//! which adapter drives which output.

use std::time::{Duration, Instant};

use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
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

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let x = x.min(self.width.saturating_sub(1));
        let y = y.min(self.height.saturating_sub(1));
        let i = y as usize * self.stride() + x as usize * 4;
        [
            self.bgra[i],
            self.bgra[i + 1],
            self.bgra[i + 2],
            self.bgra[i + 3],
        ]
    }

    /// Crop using coordinates relative to this frame's origin.
    pub fn sub_image(&self, rect: RectI) -> Option<Self> {
        let x = rect.x.clamp(0, self.width as i32);
        let y = rect.y.clamp(0, self.height as i32);
        let w = rect.w.min(self.width as i32 - x);
        let h = rect.h.min(self.height as i32 - y);
        if w <= 0 || h <= 0 {
            return None;
        }
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for row in 0..h {
            let start = (y + row) as usize * self.stride() + x as usize * 4;
            bgra.extend_from_slice(&self.bgra[start..start + w as usize * 4]);
        }
        Some(Self {
            width: w as u32,
            height: h as u32,
            bgra,
        })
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
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            Some(&mut level),
            Some(&mut context),
        )?
    };
    let device = device.expect("d3d11 device");
    let context = context.expect("d3d11 context");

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

/// Capture one screen area across monitors by stitching per-monitor grabs.
pub fn capture_region(rect: RectI, monitors: &[Monitor], include_cursor: bool) -> Option<Frame> {
    let mut frames = Vec::new();
    for monitor in monitors {
        match capture_monitor(monitor, include_cursor) {
            Ok(frame) => frames.push(frame),
            Err(_) => return None,
        }
    }
    stitch(&rect, monitors, &frames)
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