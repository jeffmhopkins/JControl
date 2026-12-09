//! One frame of one window through Windows.Graphics.Capture (ADR-0025): the window's own
//! pixels as the compositor draws them, covered or not.
//!
//! A capture item for the window (`IGraphicsCaptureItemInterop::CreateForWindow`), a frame
//! pool on a Direct3D 11 device, a session started without the pointer and, where Windows
//! allows it, without the yellow capture border; the first frame is copied to a staging
//! texture the CPU can read, and everything is closed before returning. One still image,
//! never a stream. It runs on a thread of its own with the Windows Runtime initialized
//! there, so the caller's thread is left as it was.

use std::time::{Duration, Instant};

use jc_core::platform::PlatformError;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::core::Interface as _;

/// How long the first frame may take.
const FIRST_FRAME: Duration = Duration::from_secs(2);

/// A captured frame: `width` by `height` pixels, 4 bytes each (blue, green, red, alpha), top
/// row first.
#[derive(Debug)]
pub(super) struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// One frame of window `hwnd` (its handle's value), taken on a thread of its own.
///
/// # Errors
/// [`PlatformError::Unsupported`] where Windows.Graphics.Capture is missing, and
/// [`PlatformError::Os`] when any step fails or no frame comes in time; the caller then
/// falls back to `PrintWindow`.
pub(super) fn capture(hwnd: usize) -> Result<Frame, PlatformError> {
    std::thread::Builder::new()
        .name(String::from("jcontrol-window-capture"))
        .spawn(move || {
            let _runtime = Runtime::new()?;
            take(HWND(hwnd as *mut core::ffi::c_void))
        })
        .map_err(|e| PlatformError::Os {
            op: "spawning the capture thread",
            message: e.to_string(),
        })?
        .join()
        .map_err(|_| PlatformError::Os {
            op: "Windows.Graphics.Capture",
            message: String::from("the capture thread panicked"),
        })?
}

/// The Windows Runtime, initialized on this thread until dropped.
struct Runtime;

impl Runtime {
    fn new() -> Result<Self, PlatformError> {
        // SAFETY: initializes the Windows Runtime on this new thread only, uninitialized once
        // on drop.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(os("RoInitialize"))?;
        Ok(Self)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: pairs the RoInitialize that made `self`, on the same thread.
        unsafe { RoUninitialize() };
    }
}

fn os(op: &'static str) -> impl Fn(windows::core::Error) -> PlatformError {
    move |error| PlatformError::Os {
        op,
        message: error.message(),
    }
}

fn take(hwnd: HWND) -> Result<Frame, PlatformError> {
    if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
        return Err(PlatformError::Unsupported(
            "Windows.Graphics.Capture on this version of Windows",
        ));
    }
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(os("IGraphicsCaptureItemInterop"))?;
    // SAFETY: `hwnd` may be stale, which makes the call fail; nothing else is passed.
    let item: GraphicsCaptureItem =
        unsafe { interop.CreateForWindow(hwnd) }.map_err(os("CreateForWindow"))?;
    let (device, context) = device()?;
    let dxgi: IDXGIDevice = device.cast().map_err(os("IDXGIDevice"))?;
    // SAFETY: `dxgi` is a live DXGI device for the call.
    let winrt_device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
        .and_then(|inspectable| inspectable.cast())
        .map_err(os("CreateDirect3D11DeviceFromDXGIDevice"))?;
    let size = item.Size().map_err(os("GraphicsCaptureItem.Size"))?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        size,
    )
    .map_err(os("Direct3D11CaptureFramePool"))?;
    let session = pool
        .CreateCaptureSession(&item)
        .map_err(os("CreateCaptureSession"))?;
    // Neither exists on every Windows 10; without them the capture still works.
    let _ = session.SetIsCursorCaptureEnabled(false);
    let _ = session.SetIsBorderRequired(false);
    let frame = session
        .StartCapture()
        .map_err(os("StartCapture"))
        .and_then(|()| first_frame(&pool));
    let read = frame.and_then(|frame| {
        let read = read(&device, &context, &frame);
        let _ = frame.Close();
        read
    });
    let _ = session.Close();
    let _ = pool.Close();
    read
}

/// A hardware Direct3D 11 device that can share BGRA surfaces, and its immediate context.
fn device() -> Result<(ID3D11Device, ID3D11DeviceContext), PlatformError> {
    let mut device = None;
    let mut context = None;
    // SAFETY: the out pointers are live `Option`s for the call to fill; no adapter or
    // software module is passed.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            Some(&raw mut context),
        )
    }
    .map_err(os("D3D11CreateDevice"))?;
    match (device, context) {
        (Some(device), Some(context)) => Ok((device, context)),
        _ => Err(PlatformError::Os {
            op: "D3D11CreateDevice",
            message: String::from("no device was made"),
        }),
    }
}

/// Waits for the pool's first frame.
fn first_frame(pool: &Direct3D11CaptureFramePool) -> Result<Direct3D11CaptureFrame, PlatformError> {
    let start = Instant::now();
    loop {
        // An empty pool answers an error or no frame; either means "not yet".
        if let Ok(frame) = pool.TryGetNextFrame() {
            return Ok(frame);
        }
        if start.elapsed() > FIRST_FRAME {
            return Err(PlatformError::Os {
                op: "Windows.Graphics.Capture",
                message: String::from("the window sent no frame"),
            });
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The frame's pixels, through a staging texture the CPU can map.
fn read(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    frame: &Direct3D11CaptureFrame,
) -> Result<Frame, PlatformError> {
    let content = frame.ContentSize().map_err(os("ContentSize"))?;
    let access: IDirect3DDxgiInterfaceAccess = frame
        .Surface()
        .and_then(|surface| surface.cast())
        .map_err(os("Direct3D11CaptureFrame.Surface"))?;
    // SAFETY: asks the surface for the texture it wraps, by its interface id.
    let texture: ID3D11Texture2D =
        unsafe { access.GetInterface() }.map_err(os("IDirect3DDxgiInterfaceAccess"))?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `desc` is a live struct for the call to fill.
    unsafe { texture.GetDesc(&raw mut desc) };
    let width = desc.Width.min(u32::try_from(content.Width).unwrap_or(0));
    let height = desc.Height.min(u32::try_from(content.Height).unwrap_or(0));
    if width == 0 || height == 0 {
        return Err(PlatformError::Os {
            op: "Windows.Graphics.Capture",
            message: String::from("the window's frame has no area"),
        });
    }
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0.cast_unsigned();
    desc.MiscFlags = 0;
    let mut staging = None;
    // SAFETY: `desc` describes a staging copy of the frame's texture; the out pointer is a
    // live `Option`.
    unsafe { device.CreateTexture2D(&raw const desc, None, Some(&raw mut staging)) }
        .map_err(os("CreateTexture2D"))?;
    let staging = staging.ok_or(PlatformError::Os {
        op: "CreateTexture2D",
        message: String::from("no texture was made"),
    })?;
    // SAFETY: both textures are live and alike in size and format.
    unsafe { context.CopyResource(&staging, &texture) };
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: maps the staging texture's only subresource for reading into `mapped`.
    unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped)) }
        .map_err(os("ID3D11DeviceContext.Map"))?;
    let row = width as usize * 4;
    let pitch = mapped.RowPitch as usize;
    let mut bgra = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        // SAFETY: while mapped, `pData` points at `desc.Height` rows of `RowPitch` bytes,
        // each holding at least `desc.Width` 4-byte pixels; `y < height <= desc.Height` and
        // `row <= desc.Width * 4 <= RowPitch`.
        let line =
            unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(y * pitch), row) };
        bgra.extend_from_slice(line);
    }
    // SAFETY: unmaps what was mapped above, once; `bgra` holds a copy.
    unsafe { context.Unmap(&staging, 0) };
    Ok(Frame {
        width,
        height,
        bgra,
    })
}
