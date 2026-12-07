use arboard::{Clipboard, ImageData};
use image::{ImageBuffer, ImageFormat, Rgba};
use std::borrow::Cow;
use std::io::Cursor;
use std::path::PathBuf;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, POINT};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::UI::Shell::{DragQueryFileW, DROPFILES, HDROP};

#[derive(Debug, Clone)]
pub enum ClipboardContent {
    Text(String),
    Image {
        width: u32,
        height: u32,
        png_data: Vec<u8>,
    },
    Files(Vec<PathBuf>),
}

/// Returns the current Windows clipboard sequence number (changes on every copy).
pub fn sequence_number() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// Reads the current Windows clipboard, prioritizing copied files (CF_HDROP), then text, then images.
pub fn read_clipboard() -> Option<ClipboardContent> {
    // 1. Check for copied files (CF_HDROP) from Windows Explorer
    if let Some(files) = read_clipboard_files() {
        if !files.is_empty() {
            return Some(ClipboardContent::Files(files));
        }
    }

    // 2. Check text & image via arboard
    let mut cb = Clipboard::new().ok()?;
    if let Ok(text) = cb.get_text() {
        if !text.is_empty() {
            return Some(ClipboardContent::Text(text));
        }
    }

    if let Ok(img) = cb.get_image() {
        let w = img.width as u32;
        let h = img.height as u32;
        if w > 0 && h > 0 {
            if let Some(buf) = ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, img.bytes.into_owned()) {
                let mut png_data = Vec::new();
                if buf
                    .write_to(&mut Cursor::new(&mut png_data), ImageFormat::Png)
                    .is_ok()
                {
                    return Some(ClipboardContent::Image {
                        width: w,
                        height: h,
                        png_data,
                    });
                }
            }
        }
    }

    None
}

/// Sets plain text on the Windows clipboard.
pub fn write_clipboard_text(text: &str) -> Result<(), String> {
    let mut cb = Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_text(text.to_string()).map_err(|e| e.to_string())
}

/// Decodes PNG bytes and sets the image on the Windows clipboard.
pub fn write_clipboard_image_png(png_data: &[u8]) -> Result<(), String> {
    let dyn_img = image::load_from_memory(png_data).map_err(|e| e.to_string())?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut cb = Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_image(ImageData {
        width: w as usize,
        height: h as usize,
        bytes: Cow::Owned(rgba.into_raw()),
    })
    .map_err(|e| e.to_string())
}

/// Reads file paths from the Windows clipboard (`CF_HDROP`).
pub fn read_clipboard_files() -> Option<Vec<PathBuf>> {
    unsafe {
        if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_err() {
            return None;
        }
        if OpenClipboard(HWND(std::ptr::null_mut())).is_err() {
            return None;
        }

        let result = (|| {
            let handle = GetClipboardData(CF_HDROP.0 as u32).ok()?;
            let hdrop = HDROP(handle.0);
            let count = DragQueryFileW(hdrop, 0xFFFFFFFF, None);
            if count == 0 {
                return None;
            }
            let mut paths = Vec::with_capacity(count as usize);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; (len + 1) as usize];
                DragQueryFileW(hdrop, i, Some(&mut buf));
                let s = String::from_utf16_lossy(&buf[..len as usize]);
                let p = PathBuf::from(s);
                if p.is_file() {
                    paths.push(p);
                }
            }
            Some(paths)
        })();

        let _ = CloseClipboard();
        result
    }
}

/// Places local file paths onto the Windows clipboard as `CF_HDROP` so the user can press Ctrl+V
/// in Windows Explorer or any app to paste the received files!
pub fn write_clipboard_files(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }

    // Build double-null-terminated UTF-16 list
    let mut wide_list: Vec<u16> = Vec::new();
    for p in paths {
        let s = p.to_string_lossy();
        wide_list.extend(s.encode_utf16());
        wide_list.push(0);
    }
    wide_list.push(0); // final double-null terminator

    let header_size = std::mem::size_of::<DROPFILES>();
    let total_bytes = header_size + wide_list.len() * 2;

    unsafe {
        let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes)
            .map_err(|e| format!("GlobalAlloc falló: {}", e))?;
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            return Err("GlobalLock falló".to_string());
        }

        let header = DROPFILES {
            pFiles: header_size as u32,
            pt: POINT { x: 0, y: 0 },
            fNC: false.into(),
            fWide: true.into(),
        };
        std::ptr::copy_nonoverlapping(
            (&header as *const DROPFILES) as *const u8,
            ptr,
            header_size,
        );
        std::ptr::copy_nonoverlapping(
            wide_list.as_ptr() as *const u8,
            ptr.add(header_size),
            wide_list.len() * 2,
        );
        let _ = GlobalUnlock(hmem);

        OpenClipboard(HWND(std::ptr::null_mut()))
            .map_err(|e| format!("OpenClipboard falló: {}", e))?;
        let _ = EmptyClipboard();
        let set_res = SetClipboardData(CF_HDROP.0 as u32, HANDLE(hmem.0));
        let _ = CloseClipboard();

        set_res.map_err(|e| format!("SetClipboardData falló: {}", e))?;
    }

    Ok(())
}

/// Computes a fast BLAKE3 fingerprint for clipboard content to avoid echo loops.
pub fn content_hash(content: &ClipboardContent) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    match content {
        ClipboardContent::Text(t) => {
            h.update(b"T:");
            h.update(t.as_bytes());
        }
        ClipboardContent::Image { png_data, .. } => {
            h.update(b"I:");
            h.update(png_data);
        }
        ClipboardContent::Files(paths) => {
            h.update(b"F:");
            for p in paths {
                h.update(p.to_string_lossy().as_bytes());
                h.update(b"\0");
            }
        }
    }
    *h.finalize().as_bytes()
}
