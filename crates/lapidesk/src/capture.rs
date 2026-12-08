use jpeg_encoder::{ColorType, Encoder};
use lapidesk_protocol::{MonitorInfo, VideoTile};
use windows::core::Interface;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, HMONITOR, MONITORINFOEXW, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

const TILE_SIZE: usize = 128;
const MONITORINFOF_PRIMARY: u32 = 1;

/// Returns the primary screen dimensions in physical pixels.
pub fn screen_dimensions() -> (u32, u32) {
    unsafe {
        let w = GetSystemMetrics(SM_CXSCREEN).max(1) as u32;
        let h = GetSystemMetrics(SM_CYSCREEN).max(1) as u32;
        (w, h)
    }
}

/// Returns the full virtual desktop bounding rect `(x, y, width, height)` across all monitors.
pub fn virtual_desktop_rect() -> (i32, i32, u32, u32) {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1) as u32;
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1) as u32;
        (x, y, w, h)
    }
}

/// Enumerates all active physical monitors on Windows, sorted with primary first.
pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let list = &mut *(data.0 as *mut Vec<MonitorInfo>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut _).as_bool() {
            let r = info.monitorInfo.rcMonitor;
            let w = (r.right - r.left).max(1) as u32;
            let h = (r.bottom - r.top).max(1) as u32;
            let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
            let idx = list.len();
            list.push(MonitorInfo {
                index: idx,
                name: format!("Monitor {}", idx + 1),
                x: r.left,
                y: r.top,
                width: w,
                height: h,
                is_primary,
            });
        }
        BOOL(1)
    }

    let mut monitors: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC(std::ptr::null_mut()),
            None,
            Some(enum_proc),
            LPARAM(&mut monitors as *mut _ as isize),
        );
    }

    if monitors.is_empty() {
        let (w, h) = screen_dimensions();
        monitors.push(MonitorInfo {
            index: 0,
            name: "Monitor 1".to_string(),
            x: 0,
            y: 0,
            width: w,
            height: h,
            is_primary: true,
        });
    } else {
        monitors.sort_by_key(|m| (!m.is_primary, m.x, m.y));
        for (i, m) in monitors.iter_mut().enumerate() {
            m.index = i;
            m.name = if m.is_primary {
                format!("Monitor {} (Principal)", i + 1)
            } else {
                format!("Monitor {}", i + 1)
            };
        }
    }

    monitors
}

pub fn resolve_capture_rect(monitors: &[MonitorInfo], selected: Option<usize>) -> (i32, i32, u32, u32) {
    if let Some(idx) = selected {
        if let Some(m) = monitors.get(idx) {
            return (m.x, m.y, m.width, m.height);
        }
    }
    virtual_desktop_rect()
}

// --- Hardware GPU DXGI Desktop Duplication ---

struct DxgiDuplicator {
    _device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    rx: i32,
    ry: i32,
    width: u32,
    height: u32,
}

enum DxgiResult {
    Frame,
    NoChange,
    Lost,
}

impl DxgiDuplicator {
    fn try_new(rx: i32, ry: i32, rw: u32, rh: u32) -> Option<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            let mut adapter_idx = 0u32;
            while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
                adapter_idx += 1;
                let mut out_idx = 0u32;
                while let Ok(output) = adapter.EnumOutputs(out_idx) {
                    out_idx += 1;
                    let Ok(desc) = output.GetDesc() else {
                        continue;
                    };
                    let r = desc.DesktopCoordinates;
                    let ow = (r.right - r.left).max(0) as u32;
                    let oh = (r.bottom - r.top).max(0) as u32;
                    if r.left == rx && r.top == ry && ow == rw && oh == rh {
                        let mut device: Option<ID3D11Device> = None;
                        let mut context: Option<ID3D11DeviceContext> = None;
                        let feature_levels = [D3D_FEATURE_LEVEL_11_0];
                        D3D11CreateDevice(
                            &adapter,
                            D3D_DRIVER_TYPE_UNKNOWN,
                            None,
                            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                            Some(&feature_levels),
                            D3D11_SDK_VERSION,
                            Some(&mut device),
                            None,
                            Some(&mut context),
                        )
                        .ok()?;
                        let device = device?;
                        let context = context?;
                        let output1: IDXGIOutput1 = output.cast().ok()?;
                        let duplication = output1.DuplicateOutput(&device).ok()?;

                        let staging_desc = D3D11_TEXTURE2D_DESC {
                            Width: rw,
                            Height: rh,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                                Count: 1,
                                Quality: 0,
                            },
                            Usage: D3D11_USAGE_STAGING,
                            BindFlags: 0,
                            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                            MiscFlags: 0,
                        };
                        let mut staging: Option<ID3D11Texture2D> = None;
                        device
                            .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                            .ok()?;

                        return Some(Self {
                            _device: device,
                            context,
                            duplication,
                            staging: staging?,
                            rx,
                            ry,
                            width: rw,
                            height: rh,
                        });
                    }
                }
            }
        }
        None
    }

    fn matches(&self, rx: i32, ry: i32, rw: u32, rh: u32) -> bool {
        self.rx == rx && self.ry == ry && self.width == rw && self.height == rh
    }

    fn acquire_into(&mut self, dst_bgra: &mut [u8]) -> DxgiResult {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            match self.duplication.AcquireNextFrame(0, &mut info, &mut resource) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return DxgiResult::NoChange,
                Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => return DxgiResult::Lost,
                Err(_) => return DxgiResult::Lost,
            }

            let res_ok = (|| {
                let res = resource?;
                let tex: ID3D11Texture2D = res.cast().ok()?;
                self.context.CopyResource(&self.staging, &tex);

                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .ok()?;

                let w = self.width as usize;
                let h = self.height as usize;
                let row_bytes = w * 4;
                let pitch = mapped.RowPitch as usize;
                let src_base = mapped.pData as *const u8;
                for y in 0..h {
                    let src_slice = std::slice::from_raw_parts(src_base.add(y * pitch), row_bytes);
                    let dst_off = y * row_bytes;
                    dst_bgra[dst_off..dst_off + row_bytes].copy_from_slice(src_slice);
                }

                self.context.Unmap(&self.staging, 0);
                Some(())
            })();

            let _ = self.duplication.ReleaseFrame();
            if res_ok.is_some() {
                DxgiResult::Frame
            } else {
                DxgiResult::Lost
            }
        }
    }
}

/// Hybrid GPU (DXGI Desktop Duplication) + GDI `BitBlt` screen capturer with automatic
/// 4K->1080p downscaling, dirty-tile delta detection, and SIMD JPEG encoding.
pub struct ScreenCapturer {
    dxgi: Option<DxgiDuplicator>,
    dxgi_retry_cooldown: u32,
    region_x: i32,
    region_y: i32,
    raw_w: usize,
    raw_h: usize,
    raw_bgra: Vec<u8>,
    out_w: usize,
    out_h: usize,
    prev_bgra: Vec<u8>,
    curr_bgra: Vec<u8>,
    tile_rgb_scratch: Vec<u8>,
}

impl ScreenCapturer {
    pub fn new() -> Self {
        let (w, h) = screen_dimensions();
        let size = (w as usize) * (h as usize) * 4;
        Self {
            dxgi: None,
            dxgi_retry_cooldown: 0,
            region_x: 0,
            region_y: 0,
            raw_w: w as usize,
            raw_h: h as usize,
            raw_bgra: vec![0u8; size],
            out_w: w as usize,
            out_h: h as usize,
            prev_bgra: Vec::new(),
            curr_bgra: vec![0u8; size],
            tile_rgb_scratch: vec![0u8; TILE_SIZE * TILE_SIZE * 3],
        }
    }

    pub fn capture_region_tiles(
        &mut self,
        rx: i32,
        ry: i32,
        rw: u32,
        rh: u32,
        quality: u8,
        force_full: bool,
    ) -> Result<(u32, u32, bool, Vec<VideoTile>), String> {
        crate::elevate::sync_thread_to_input_desktop();

        let rw_usize = rw.max(1) as usize;
        let rh_usize = rh.max(1) as usize;
        let raw_needed = rw_usize * rh_usize * 4;
        if self.raw_bgra.len() != raw_needed {
            self.raw_bgra.resize(raw_needed, 0);
            self.raw_w = rw_usize;
            self.raw_h = rh_usize;
        }

        // Auto-downscale 2x on HiDPI / 4K displays (>1920px wide) unless quality is High (>=80)
        let downscale_2x = rw_usize > 1920 && quality < 80;
        let out_w = if downscale_2x { rw_usize / 2 } else { rw_usize };
        let out_h = if downscale_2x { rh_usize / 2 } else { rh_usize };
        let out_needed = out_w * out_h * 4;

        let mut is_full = force_full;
        if rx != self.region_x
            || ry != self.region_y
            || out_w != self.out_w
            || out_h != self.out_h
            || self.prev_bgra.len() != out_needed
        {
            self.region_x = rx;
            self.region_y = ry;
            self.out_w = out_w;
            self.out_h = out_h;
            self.curr_bgra.resize(out_needed, 0);
            self.prev_bgra.clear();
            is_full = true;
        }

        // 1. Try DXGI Desktop Duplication first (fast GPU capture, ~0% CPU when idle)
        if self.dxgi.as_ref().map(|d| !d.matches(rx, ry, rw, rh)).unwrap_or(false) {
            self.dxgi = None;
        }
        if self.dxgi.is_none() {
            if self.dxgi_retry_cooldown == 0 {
                self.dxgi = DxgiDuplicator::try_new(rx, ry, rw, rh);
                if self.dxgi.is_none() {
                    self.dxgi_retry_cooldown = 45; // retry DXGI periodically if desktop recovers
                }
            } else {
                self.dxgi_retry_cooldown -= 1;
            }
        }

        let mut captured_via_dxgi = false;
        if let Some(dup) = self.dxgi.as_mut() {
            match dup.acquire_into(&mut self.raw_bgra) {
                DxgiResult::Frame => {
                    captured_via_dxgi = true;
                }
                DxgiResult::NoChange => {
                    if !is_full && self.prev_bgra.len() == out_needed {
                        return Ok((out_w as u32, out_h as u32, false, Vec::new()));
                    }
                    // Need a full keyframe even though DXGI had no new delta -> use GDI once
                }
                DxgiResult::Lost => {
                    self.dxgi = None;
                    self.dxgi_retry_cooldown = 30;
                }
            }
        }

        // 2. Fallback to GDI BitBlt (UAC Secure Desktop, Lock Screen, combined multi-monitor, or initial keyframe)
        if !captured_via_dxgi {
            capture_gdi_into(rx, ry, rw_usize, rh_usize, &mut self.raw_bgra)?;
        }

        // 3. Apply fast 2x box downscale if enabled, otherwise copy raw BGRA
        if downscale_2x {
            downscale_bgra_2x(&self.raw_bgra, rw_usize, rh_usize, &mut self.curr_bgra, out_w, out_h);
        } else {
            self.curr_bgra.copy_from_slice(&self.raw_bgra);
        }

        // 4. Dirty-tile comparison + SIMD JPEG encoding
        let stride = out_w * 4;
        let mut tiles = Vec::new();
        let clamped_q = quality.clamp(25, 95);

        let mut ty = 0;
        while ty < out_h {
            let th = TILE_SIZE.min(out_h - ty);
            let mut tx = 0;
            while tx < out_w {
                let tw = TILE_SIZE.min(out_w - tx);

                let changed = if is_full || self.prev_bgra.len() != out_needed {
                    true
                } else {
                    let mut diff = false;
                    let row_bytes = tw * 4;
                    for row in 0..th {
                        let off = (ty + row) * stride + tx * 4;
                        if self.curr_bgra[off..off + row_bytes]
                            != self.prev_bgra[off..off + row_bytes]
                        {
                            diff = true;
                            break;
                        }
                    }
                    diff
                };

                if changed {
                    let rgb_len = tw * th * 3;
                    if self.tile_rgb_scratch.len() < rgb_len {
                        self.tile_rgb_scratch.resize(rgb_len, 0);
                    }
                    let mut dst = 0;
                    for row in 0..th {
                        let row_start = (ty + row) * stride + tx * 4;
                        let src_row = &self.curr_bgra[row_start..row_start + tw * 4];
                        for px in src_row.chunks_exact(4) {
                            self.tile_rgb_scratch[dst] = px[2];
                            self.tile_rgb_scratch[dst + 1] = px[1];
                            self.tile_rgb_scratch[dst + 2] = px[0];
                            dst += 3;
                        }
                    }

                    let mut jpeg_buf = Vec::with_capacity(4096);
                    let encoder = Encoder::new(&mut jpeg_buf, clamped_q);
                    if encoder
                        .encode(
                            &self.tile_rgb_scratch[..rgb_len],
                            tw as u16,
                            th as u16,
                            ColorType::Rgb,
                        )
                        .is_ok()
                    {
                        tiles.push(VideoTile {
                            x: tx as u16,
                            y: ty as u16,
                            w: tw as u16,
                            h: th as u16,
                            jpeg_data: jpeg_buf,
                        });
                    }
                }

                tx += TILE_SIZE;
            }
            ty += TILE_SIZE;
        }

        if self.prev_bgra.len() != out_needed {
            self.prev_bgra = self.curr_bgra.clone();
        } else if !tiles.is_empty() {
            self.prev_bgra.copy_from_slice(&self.curr_bgra);
        }

        Ok((out_w as u32, out_h as u32, is_full, tiles))
    }
}

fn downscale_bgra_2x(
    src: &[u8],
    sw: usize,
    _sh: usize,
    dst: &mut [u8],
    dw: usize,
    dh: usize,
) {
    let s_stride = sw * 4;
    let d_stride = dw * 4;
    for y in 0..dh {
        let sy0 = (y * 2) * s_stride;
        let sy1 = (y * 2 + 1) * s_stride;
        let dy = y * d_stride;
        for x in 0..dw {
            let sx = x * 8;
            let dx = dy + x * 4;
            for c in 0..3 {
                let sum = src[sy0 + sx + c] as u32
                    + src[sy0 + sx + 4 + c] as u32
                    + src[sy1 + sx + c] as u32
                    + src[sy1 + sx + 4 + c] as u32;
                dst[dx + c] = (sum >> 2) as u8;
            }
            dst[dx + 3] = 255;
        }
    }
}

fn capture_gdi_into(rx: i32, ry: i32, w: usize, h: usize, dst_bgra: &mut [u8]) -> Result<(), String> {
    unsafe {
        let hdc_screen = GetDC(HWND(std::ptr::null_mut()));
        if hdc_screen.is_invalid() {
            return Err("No se pudo obtener el DC de pantalla".to_string());
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        if hdc_mem.is_invalid() {
            ReleaseDC(HWND(std::ptr::null_mut()), hdc_screen);
            return Err("No se pudo crear DC compatible".to_string());
        }
        let hbm = CreateCompatibleBitmap(hdc_screen, w as i32, h as i32);
        if hbm.is_invalid() {
            let _ = DeleteDC(hdc_mem);
            ReleaseDC(HWND(std::ptr::null_mut()), hdc_screen);
            return Err("No se pudo crear bitmap compatible".to_string());
        }

        let old_obj = SelectObject(hdc_mem, hbm);
        let blt_ok = BitBlt(
            hdc_mem,
            0,
            0,
            w as i32,
            h as i32,
            hdc_screen,
            rx,
            ry,
            SRCCOPY,
        );

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [Default::default()],
        };

        let lines = if blt_ok.is_ok() {
            GetDIBits(
                hdc_mem,
                hbm,
                0,
                h as u32,
                Some(dst_bgra.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        SelectObject(hdc_mem, old_obj);
        let _ = DeleteObject(hbm);
        let _ = DeleteDC(hdc_mem);
        ReleaseDC(HWND(std::ptr::null_mut()), hdc_screen);

        if lines == 0 {
            return Err("GetDIBits falló (¿pantalla bloqueada o UAC?)".to_string());
        }
    }
    Ok(())
}
