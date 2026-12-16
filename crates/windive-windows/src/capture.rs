use std::ffi::c_void;
use std::io::Cursor;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use windows::core::Interface;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    MonitorFromPoint, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTOPRIMARY, SRCCOPY,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsWindow};

use crate::window_ctx::WindowContext;

const MAX_WIDTH: u32 = 1600;
const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2u32);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedScreen {
    pub base64_png: String,
    /// Virtual desktop origin X in physical pixels (`SM_XVIRTUALSCREEN`, or window left).
    #[serde(default)]
    pub screen_x: i32,
    /// Virtual desktop origin Y in physical pixels (`SM_YVIRTUALSCREEN`, or window top).
    #[serde(default)]
    pub screen_y: i32,
    /// Physical captured width in pixels (`SM_CXVIRTUALSCREEN`, or window width).
    pub width: i32,
    /// Physical captured height in pixels (`SM_CYVIRTUALSCREEN`, or window height).
    pub height: i32,
    /// Encoded PNG image width in pixels (may be downscaled from physical screen width).
    #[serde(default)]
    pub image_width: i32,
    /// Encoded PNG image height in pixels (may be downscaled from physical screen height).
    #[serde(default)]
    pub image_height: i32,
}

pub type CaptureFrame = CapturedScreen;

struct ScreenDcGuard(HDC);
impl Drop for ScreenDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = ReleaseDC(HWND(std::ptr::null_mut()), self.0);
            }
        }
    }
}

struct MemDcGuard(HDC);
impl Drop for MemDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct BitmapGuard(HBITMAP);
impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

struct RoGuard(bool);
impl Drop for RoGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                RoUninitialize();
            }
        }
    }
}

pub struct ScreenCapture;

impl ScreenCapture {
    /// Captures the full virtual desktop via Win32 GDI `BitBlt` spanning `(virt_x, virt_y, virt_w, virt_h)`,
    /// with WGC monitor fallback if GDI returns an all-black/empty frame.
    /// Resizes down if wider than `MAX_WIDTH` and encodes as base64 PNG.
    pub fn capture_primary_screen_base64() -> Result<CapturedScreen> {
        Self::capture_virtual_screen_base64()
    }

    /// Captures the full multi-monitor virtual screen `(virt_x, virt_y, virt_w, virt_h)` via GDI `BitBlt`
    /// with WGC monitor capture fallback when GDI produces an all-black frame.
    pub fn capture_virtual_screen_base64() -> Result<CapturedScreen> {
        let (virt_x, virt_y, virt_w, virt_h) = WindowContext::virtual_screen_bounds();
        if virt_w <= 0 || virt_h <= 0 {
            bail!("Invalid virtual screen dimensions: {virt_w}x{virt_h}");
        }

        let gdi_result = unsafe { bitblt_region_bgra(virt_x, virt_y, virt_w, virt_h) };
        match gdi_result {
            Ok(bgra) => {
                if is_all_black_bgra(&bgra) {
                    // Fallback to WGC monitor capture if GDI returned an all-black surface.
                    if let Ok((wgc_bgra, w, h)) = capture_primary_monitor_via_wgc() {
                        if !is_all_black_bgra(&wgc_bgra) {
                            return encode_bgra_capture(wgc_bgra, 0, 0, w as i32, h as i32);
                        }
                    }
                }
                encode_bgra_capture(bgra, virt_x, virt_y, virt_w, virt_h)
            }
            Err(gdi_err) => {
                // Attempt WGC monitor capture if GDI BitBlt failed outright.
                match capture_primary_monitor_via_wgc() {
                    Ok((wgc_bgra, w, h)) if !is_all_black_bgra(&wgc_bgra) => {
                        encode_bgra_capture(wgc_bgra, 0, 0, w as i32, h as i32)
                    }
                    Ok(_) => Err(gdi_err).context("GDI BitBlt failed and WGC fallback returned black"),
                    Err(wgc_err) => Err(gdi_err)
                        .context(format!("GDI BitBlt failed and WGC fallback failed: {wgc_err}")),
                }
            }
        }
    }

    /// Captures a specific window using the CUA multi-backend ladder:
    /// `PrintWindow(PW_RENDERFULLCONTENT)` -> WGC (Hardware) -> WGC (WARP) -> screen-region `BitBlt`.
    pub fn capture_window_base64(hwnd_raw: isize) -> Result<CapturedScreen> {
        if hwnd_raw == 0 {
            bail!("Cannot capture null HWND");
        }
        let hwnd = HWND(hwnd_raw as *mut c_void);
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                bail!("Target HWND 0x{hwnd_raw:x} is not a valid window");
            }
            if IsIconic(hwnd).as_bool() {
                bail!("Target window is minimized; restore it before capturing");
            }
        }

        let (win_x, win_y, win_w, win_h) = unsafe { window_capture_bounds(hwnd) }?;

        // 1. PrintWindow(PW_RENDERFULLCONTENT)
        if let Ok(bgra) = unsafe { print_window_bgra(hwnd, win_w, win_h) } {
            if !is_mostly_black_bgra(&bgra) {
                return encode_bgra_capture(bgra, win_x, win_y, win_w, win_h);
            }
        }

        // 2. WGC Hardware -> 3. WGC WARP
        if let Ok((bgra, w, h)) = capture_window_via_wgc_checked(hwnd, D3D_DRIVER_TYPE_HARDWARE)
            .or_else(|_| capture_window_via_wgc_checked(hwnd, D3D_DRIVER_TYPE_WARP))
        {
            return encode_bgra_capture(bgra, win_x, win_y, w as i32, h as i32);
        }

        // 4. Screen-region BitBlt fallback
        let bgra = unsafe { bitblt_region_bgra(win_x, win_y, win_w, win_h) }?;
        encode_bgra_capture(bgra, win_x, win_y, win_w, win_h)
    }
}

/// Probes whether screen capture is functional in the current Windows session.
pub fn probe_capture_capability() -> (bool, String) {
    let wgc_supported = GraphicsCaptureSession::IsSupported().unwrap_or(false);
    let (vx, vy, vw, vh) = WindowContext::virtual_screen_bounds();
    if vw <= 0 || vh <= 0 {
        return (false, format!("Invalid virtual screen bounds ({vw}x{vh})"));
    }

    // Probe a tiny 16x16 GDI BitBlt from the desktop DC so we never allocate a full frame just to probe.
    let gdi_ok = unsafe { bitblt_region_bgra(vx, vy, vw.min(16), vh.min(16)).is_ok() };

    if gdi_ok {
        let wgc_note = if wgc_supported {
            "WGC supported"
        } else {
            "WGC unavailable (using GDI/PrintWindow)"
        };
        (
            true,
            format!("Virtual desktop {vw}x{vh} at ({vx},{vy}), GDI BitBlt OK, {wgc_note}"),
        )
    } else if wgc_supported {
        (
            true,
            format!("GDI BitBlt unavailable, WGC supported ({vw}x{vh})"),
        )
    } else {
        (
            false,
            "Both GDI GetDC/BitBlt and Windows.Graphics.Capture are unavailable".to_string(),
        )
    }
}

unsafe fn bitblt_region_bgra(x: i32, y: i32, width: i32, height: i32) -> Result<Vec<u8>> {
    if width <= 0 || height <= 0 {
        bail!("Invalid BitBlt dimensions: {width}x{height}");
    }

    let screen_dc = GetDC(HWND(std::ptr::null_mut()));
    if screen_dc.is_invalid() {
        bail!("GetDC(NULL) failed");
    }
    let _screen_dc_guard = ScreenDcGuard(screen_dc);

    let mem_dc = CreateCompatibleDC(screen_dc);
    if mem_dc.is_invalid() {
        bail!("CreateCompatibleDC failed");
    }
    let _mem_dc_guard = MemDcGuard(mem_dc);

    let bitmap = CreateCompatibleBitmap(screen_dc, width, height);
    if bitmap.is_invalid() {
        bail!("CreateCompatibleBitmap failed");
    }
    let _bitmap_guard = BitmapGuard(bitmap);

    let old_obj = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
    if old_obj.is_invalid() {
        bail!("SelectObject failed");
    }

    let bitblt_res = BitBlt(mem_dc, 0, 0, width, height, screen_dc, x, y, SRCCOPY);
    let _ = SelectObject(mem_dc, old_obj);
    bitblt_res.context("BitBlt failed")?;

    read_bitmap_bgra(mem_dc, bitmap, width, height)
}

unsafe fn print_window_bgra(hwnd: HWND, width: i32, height: i32) -> Result<Vec<u8>> {
    let screen_dc = GetDC(HWND(std::ptr::null_mut()));
    if screen_dc.is_invalid() {
        bail!("GetDC(NULL) failed");
    }
    let _screen_dc_guard = ScreenDcGuard(screen_dc);

    let mem_dc = CreateCompatibleDC(screen_dc);
    if mem_dc.is_invalid() {
        bail!("CreateCompatibleDC failed");
    }
    let _mem_dc_guard = MemDcGuard(mem_dc);

    let bitmap = CreateCompatibleBitmap(screen_dc, width, height);
    if bitmap.is_invalid() {
        bail!("CreateCompatibleBitmap failed");
    }
    let _bitmap_guard = BitmapGuard(bitmap);

    let old_obj = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
    if old_obj.is_invalid() {
        bail!("SelectObject failed");
    }

    let ok = PrintWindow(hwnd, mem_dc, PW_RENDERFULLCONTENT).as_bool();
    let _ = SelectObject(mem_dc, old_obj);
    if !ok {
        bail!("PrintWindow(PW_RENDERFULLCONTENT) returned FALSE");
    }

    read_bitmap_bgra(mem_dc, bitmap, width, height)
}

unsafe fn read_bitmap_bgra(
    mem_dc: HDC,
    bitmap: HBITMAP,
    width: i32,
    height: i32,
) -> Result<Vec<u8>> {
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // Top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [Default::default(); 1],
    };

    let byte_len = (width as usize) * (height as usize) * 4;
    let mut pixels = vec![0u8; byte_len];

    let lines = GetDIBits(
        mem_dc,
        bitmap,
        0,
        height as u32,
        Some(pixels.as_mut_ptr() as *mut c_void),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    if lines == 0 {
        bail!("GetDIBits failed");
    }
    Ok(pixels)
}

unsafe fn window_capture_bounds(hwnd: HWND) -> Result<(i32, i32, i32, i32)> {
    let mut dwm = RECT::default();
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        &mut dwm as *mut _ as *mut c_void,
        std::mem::size_of::<RECT>() as u32,
    )
    .is_ok()
    {
        let w = dwm.right - dwm.left;
        let h = dwm.bottom - dwm.top;
        if w > 0 && h > 0 {
            return Ok((dwm.left, dwm.top, w, h));
        }
    }

    let mut rect = RECT::default();
    GetWindowRect(hwnd, &mut rect).context("GetWindowRect failed")?;
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w <= 0 || h <= 0 {
        bail!("Window has invalid dimensions: {w}x{h}");
    }
    Ok((rect.left, rect.top, w, h))
}

fn capture_primary_monitor_via_wgc() -> Result<(Vec<u8>, u32, u32)> {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if hmon.0.is_null() {
            bail!("MonitorFromPoint returned null HMONITOR");
        }
        wgc_capture_with(D3D_DRIVER_TYPE_HARDWARE, |interop| {
            interop
                .CreateForMonitor(hmon)
                .context("IGraphicsCaptureItemInterop::CreateForMonitor failed")
        })
        .or_else(|_| {
            wgc_capture_with(D3D_DRIVER_TYPE_WARP, |interop| {
                interop
                    .CreateForMonitor(hmon)
                    .context("IGraphicsCaptureItemInterop::CreateForMonitor (WARP) failed")
            })
        })
    }
}

fn capture_window_via_wgc_checked(
    hwnd: HWND,
    driver_type: D3D_DRIVER_TYPE,
) -> Result<(Vec<u8>, u32, u32)> {
    let (bgra, w, h) = unsafe {
        wgc_capture_with(driver_type, |interop| {
            interop
                .CreateForWindow(hwnd)
                .context("IGraphicsCaptureItemInterop::CreateForWindow failed")
        })
    }?;
    if w == 0 || h == 0 || is_all_black_bgra(&bgra) {
        bail!("WGC returned empty or all-black window frame");
    }
    Ok((bgra, w, h))
}

unsafe fn init_winrt_mta() -> Result<RoGuard> {
    match RoInitialize(RO_INIT_MULTITHREADED) {
        Ok(()) => Ok(RoGuard(true)),
        Err(err) if err.code() == RPC_E_CHANGED_MODE => Ok(RoGuard(false)),
        Err(err) => Err(anyhow::anyhow!("RoInitialize failed: {err}")),
    }
}

unsafe fn wgc_capture_with<F>(
    driver_type: D3D_DRIVER_TYPE,
    create_item: F,
) -> Result<(Vec<u8>, u32, u32)>
where
    F: FnOnce(&IGraphicsCaptureItemInterop) -> Result<GraphicsCaptureItem>,
{
    if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
        bail!("Windows.Graphics.Capture is not supported on this OS/session");
    }

    let _ro_guard = init_winrt_mta()?;

    let mut d3d_device: Option<ID3D11Device> = None;
    let mut d3d_context: Option<ID3D11DeviceContext> = None;
    D3D11CreateDevice(
        None,
        driver_type,
        HMODULE(std::ptr::null_mut()),
        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        Some(&[D3D_FEATURE_LEVEL_11_0]),
        D3D11_SDK_VERSION,
        Some(&mut d3d_device),
        None,
        Some(&mut d3d_context),
    )
    .with_context(|| format!("D3D11CreateDevice({driver_type:?}) failed"))?;

    let d3d_device = d3d_device.context("D3D11CreateDevice returned None device")?;
    let d3d_context = d3d_context.context("D3D11CreateDevice returned None context")?;

    let dxgi_device: IDXGIDevice = d3d_device.cast().context("ID3D11Device -> IDXGIDevice")?;
    let inspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device)
        .context("CreateDirect3D11DeviceFromDXGIDevice failed")?;
    let direct3d_device: IDirect3DDevice = inspectable
        .cast()
        .context("IDirect3DDevice cast failed")?;

    let interop: IGraphicsCaptureItemInterop =
        windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .context("IGraphicsCaptureItemInterop factory lookup failed")?;
    let item = create_item(&interop)?;
    let item_size = item.Size().context("GraphicsCaptureItem::Size")?;
    if item_size.Width <= 0 || item_size.Height <= 0 {
        bail!(
            "WGC item size is {}x{}",
            item_size.Width,
            item_size.Height
        );
    }

    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &direct3d_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        item_size,
    )
    .context("Direct3D11CaptureFramePool::CreateFreeThreaded failed")?;
    let session = pool
        .CreateCaptureSession(&item)
        .context("CreateCaptureSession failed")?;

    // Best-effort border/cursor suppression (Win11+ / 2004+; ignored on older builds).
    let _ = session.SetIsBorderRequired(false);
    let _ = session.SetIsCursorCaptureEnabled(false);

    session
        .StartCapture()
        .context("GraphicsCaptureSession::StartCapture failed")?;

    let deadline = std::time::Instant::now() + Duration::from_millis(1200);
    let mut frame_opt = None;
    while std::time::Instant::now() < deadline {
        if let Ok(frame) = pool.TryGetNextFrame() {
            frame_opt = Some(frame);
            break;
        }
        std::thread::sleep(Duration::from_millis(35));
    }
    let frame = frame_opt.ok_or_else(|| {
        let _ = session.Close();
        let _ = pool.Close();
        anyhow::anyhow!("WGC TryGetNextFrame timed out")
    })?;

    let surface = frame.Surface().context("frame.Surface")?;
    let access: IDirect3DDxgiInterfaceAccess = surface
        .cast()
        .context("IDirect3DSurface -> IDirect3DDxgiInterfaceAccess")?;
    let frame_texture: ID3D11Texture2D = access
        .GetInterface()
        .context("IDirect3DDxgiInterfaceAccess::GetInterface(ID3D11Texture2D)")?;

    let mut desc = D3D11_TEXTURE2D_DESC::default();
    frame_texture.GetDesc(&mut desc);
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;

    let mut staging: Option<ID3D11Texture2D> = None;
    d3d_device
        .CreateTexture2D(&desc, None, Some(&mut staging))
        .context("CreateTexture2D(staging) failed")?;
    let staging = staging.context("CreateTexture2D returned None")?;
    d3d_context.CopyResource(&staging, &frame_texture);

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    d3d_context
        .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        .context("ID3D11DeviceContext::Map failed")?;

    let width = desc.Width as usize;
    let height = desc.Height as usize;
    let stride = mapped.RowPitch as usize;
    let mut bgra = vec![0u8; width * height * 4];
    let src_base = mapped.pData as *const u8;
    for row in 0..height {
        std::ptr::copy_nonoverlapping(
            src_base.add(row * stride),
            bgra.as_mut_ptr().add(row * width * 4),
            width * 4,
        );
    }
    d3d_context.Unmap(&staging, 0);

    let _ = session.Close();
    let _ = pool.Close();

    Ok((bgra, desc.Width, desc.Height))
}

fn encode_bgra_capture(
    mut bgra: Vec<u8>,
    screen_x: i32,
    screen_y: i32,
    width: i32,
    height: i32,
) -> Result<CapturedScreen> {
    if width <= 0 || height <= 0 {
        bail!("Invalid capture dimensions: {width}x{height}");
    }
    // Convert BGRA -> RGBA and force opaque alpha.
    for chunk in bgra.chunks_exact_mut(4) {
        chunk.swap(0, 2);
        chunk[3] = 255;
    }

    let rgba_img = RgbaImage::from_raw(width as u32, height as u32, bgra)
        .context("Failed to construct RgbaImage from captured pixels")?;
    let (final_img, final_w, final_h) = resize_if_needed(rgba_img, MAX_WIDTH);

    let mut png_bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(final_img)
        .write_to(&mut png_bytes, ImageFormat::Png)
        .context("Failed to encode captured screen as PNG")?;

    let base64_png = BASE64_STANDARD.encode(png_bytes.into_inner());

    Ok(CapturedScreen {
        base64_png,
        screen_x,
        screen_y,
        width,
        height,
        image_width: final_w as i32,
        image_height: final_h as i32,
    })
}

pub(crate) fn is_all_black_bgra(bgra: &[u8]) -> bool {
    if bgra.len() < 4 {
        return true;
    }
    bgra.chunks_exact(4)
        .all(|px| px[0] == 0 && px[1] == 0 && px[2] == 0)
}

pub(crate) fn is_mostly_black_bgra(bgra: &[u8]) -> bool {
    if bgra.len() < 16 {
        return true;
    }
    let pixel_count = bgra.len() / 4;
    let stride = (pixel_count / 1024).max(1);
    let mut sampled = 0usize;
    let mut black = 0usize;
    for i in (0..pixel_count).step_by(stride) {
        let off = i * 4;
        if bgra[off] == 0 && bgra[off + 1] == 0 && bgra[off + 2] == 0 {
            black += 1;
        }
        sampled += 1;
    }
    sampled > 0 && (black * 200) >= (sampled * 199)
}

fn resize_if_needed(img: RgbaImage, max_width: u32) -> (RgbaImage, u32, u32) {
    let (w, h) = img.dimensions();
    if w <= max_width || w == 0 {
        return (img, w, h);
    }
    let scale = max_width as f64 / w as f64;
    let new_h = ((h as f64) * scale).round().max(1.0) as u32;
    let resized = image::imageops::resize(&img, max_width, new_h, FilterType::Triangle);
    (resized, max_width, new_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_if_needed_downscales_wide_image() {
        let img = RgbaImage::new(3200, 1800);
        let (out, w, h) = resize_if_needed(img, 1600);
        assert_eq!(w, 1600);
        assert_eq!(h, 900);
        assert_eq!(out.dimensions(), (1600, 900));
    }

    #[test]
    fn resize_if_needed_keeps_small_image() {
        let img = RgbaImage::new(1280, 720);
        let (out, w, h) = resize_if_needed(img, 1600);
        assert_eq!(w, 1280);
        assert_eq!(h, 720);
        assert_eq!(out.dimensions(), (1280, 720));
    }

    #[test]
    fn black_frame_heuristics_detect_empty_and_non_empty_buffers() {
        let black = vec![0u8; 64 * 4];
        assert!(is_all_black_bgra(&black));
        assert!(is_mostly_black_bgra(&black));

        let mut single_pixel = black.clone();
        single_pixel[0] = 42;
        assert!(!is_all_black_bgra(&single_pixel));

        let white = vec![255u8; 64 * 4];
        assert!(!is_all_black_bgra(&white));
        assert!(!is_mostly_black_bgra(&white));
    }

    #[test]
    fn capture_virtual_screen_returns_valid_png_and_origin() {
        let cap = ScreenCapture::capture_primary_screen_base64()
            .expect("capture_primary_screen_base64 should succeed in interactive desktop");
        assert!(cap.width > 0);
        assert!(cap.height > 0);
        assert!(cap.image_width > 0 && cap.image_width <= MAX_WIDTH as i32);
        assert!(cap.image_height > 0);
        let bytes = BASE64_STANDARD
            .decode(&cap.base64_png)
            .expect("valid base64 PNG");
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let (ok, detail) = probe_capture_capability();
        assert!(ok, "capture probe should succeed: {detail}");
    }
}
