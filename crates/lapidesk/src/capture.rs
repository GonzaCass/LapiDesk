use jpeg_encoder::{ColorType, Encoder};
use lapidesk_protocol::{MonitorInfo, VideoTile};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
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
        // Put primary monitor first, then left-to-right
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

/// Resolves the capture rectangle `(x, y, width, height)` for the selected monitor index
/// (`None` = all monitors combined).
pub fn resolve_capture_rect(monitors: &[MonitorInfo], selected: Option<usize>) -> (i32, i32, u32, u32) {
    if let Some(idx) = selected {
        if let Some(m) = monitors.get(idx) {
            return (m.x, m.y, m.width, m.height);
        }
    }
    virtual_desktop_rect()
}

/// Fast Windows GDI screen capturer with multi-monitor region support, dirty-tile delta detection,
/// and SIMD JPEG encoding. Also supports switching to the active input desktop (Secure Desktop / UAC)
/// when running as a SYSTEM service.
pub struct ScreenCapturer {
    region_x: i32,
    region_y: i32,
    width: usize,
    height: usize,
    prev_bgra: Vec<u8>,
    curr_bgra: Vec<u8>,
    tile_rgb_scratch: Vec<u8>,
}

impl ScreenCapturer {
    pub fn new() -> Self {
        let (w, h) = screen_dimensions();
        let size = (w as usize) * (h as usize) * 4;
        Self {
            region_x: 0,
            region_y: 0,
            width: w as usize,
            height: h as usize,
            prev_bgra: Vec::new(),
            curr_bgra: vec![0u8; size],
            tile_rgb_scratch: vec![0u8; TILE_SIZE * TILE_SIZE * 3],
        }
    }

    /// Captures the requested screen region `(rx, ry, rw, rh)` and returns only changed JPEG tiles.
    pub fn capture_region_tiles(
        &mut self,
        rx: i32,
        ry: i32,
        rw: u32,
        rh: u32,
        quality: u8,
        force_full: bool,
    ) -> Result<(u32, u32, bool, Vec<VideoTile>), String> {
        // When running as SYSTEM service, make sure this thread is attached to the current input desktop
        // (allows capturing UAC Secure Desktop and Lock Screen seamlessly).
        crate::elevate::sync_thread_to_input_desktop();

        let w = rw.max(1) as usize;
        let h = rh.max(1) as usize;
        let needed = w * h * 4;

        let mut is_full = force_full;
        if rx != self.region_x
            || ry != self.region_y
            || w != self.width
            || h != self.height
            || self.prev_bgra.len() != needed
        {
            self.region_x = rx;
            self.region_y = ry;
            self.width = w;
            self.height = h;
            self.curr_bgra.resize(needed, 0);
            self.prev_bgra.clear();
            is_full = true;
        }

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
                    Some(self.curr_bgra.as_mut_ptr() as *mut _),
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

        let stride = w * 4;
        let mut tiles = Vec::new();
        let clamped_q = quality.clamp(25, 95);

        let mut ty = 0;
        while ty < h {
            let th = TILE_SIZE.min(h - ty);
            let mut tx = 0;
            while tx < w {
                let tw = TILE_SIZE.min(w - tx);

                let changed = if is_full || self.prev_bgra.len() != needed {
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

        if self.prev_bgra.len() != needed {
            self.prev_bgra = self.curr_bgra.clone();
        } else if !tiles.is_empty() {
            self.prev_bgra.copy_from_slice(&self.curr_bgra);
        }

        Ok((rw, rh, is_full, tiles))
    }
}
