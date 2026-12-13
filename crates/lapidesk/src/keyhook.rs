use lapidesk_protocol::SessionMessage;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetAncestor, GetForegroundWindow, GetMessageW,
    GetWindowThreadProcessId, IsChild, PostThreadMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, GA_ROOT, HHOOK, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN,
    WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

static CAPTURE_ENABLED: AtomicBool = AtomicBool::new(false);
static WIN_HELD: AtomicBool = AtomicBool::new(false);
static OUR_PID: AtomicU32 = AtomicU32::new(0);
static OUR_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_TX: Mutex<Option<mpsc::Sender<SessionMessage>>> = Mutex::new(None);

pub fn set_main_hwnd(hwnd: isize) {
    OUR_HWND.store(hwnd, Ordering::Relaxed);
    OUR_PID.store(unsafe { GetCurrentProcessId() }, Ordering::Relaxed);
}

fn is_lapidesk_foreground() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return false;
        }
        let our_raw = OUR_HWND.load(Ordering::Relaxed);
        if our_raw != 0 {
            let our_hwnd = HWND(our_raw as *mut _);
            if hwnd == our_hwnd
                || GetAncestor(hwnd, GA_ROOT) == our_hwnd
                || IsChild(our_hwnd, hwnd).as_bool()
            {
                return true;
            }
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid != 0 && pid == OUR_PID.load(Ordering::Relaxed)
    }
}

fn is_key_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && CAPTURE_ENABLED.load(Ordering::Relaxed) && is_lapidesk_foreground() {
        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

        if is_down || is_up {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let vk = kb.vkCode as u16;
            let pressed = is_down;

            let is_win = vk == 0x5B || vk == 0x5C; // VK_LWIN / VK_RWIN
            let alt_down = is_key_down(0x12); // VK_MENU
            let ctrl_down = is_key_down(0x11); // VK_CONTROL
            let shift_down = is_key_down(0x10); // VK_SHIFT

            if is_win {
                WIN_HELD.store(pressed, Ordering::Relaxed);
                send_vk(vk, pressed);
                return LRESULT(1);
            }

            let win_down = WIN_HELD.load(Ordering::Relaxed);

            // Intercept Win+<key> (Win+R, Win+Tab, Win+E, Win+D, Win+L, etc.)
            if win_down {
                send_vk(vk, pressed);
                return LRESULT(1);
            }

            // Intercept Alt+Tab / Alt+Shift+Tab / Alt+Esc
            if alt_down && (vk == 0x09 || vk == 0x1B) {
                if pressed {
                    send_vk(0x12, true);
                }
                send_vk(vk, pressed);
                return LRESULT(1);
            }

            // Intercept Ctrl+Shift+Esc (Task Manager)
            if ctrl_down && shift_down && vk == 0x1B {
                send_vk(vk, pressed);
                return LRESULT(1);
            }
        }
    } else if !is_lapidesk_foreground() && WIN_HELD.swap(false, Ordering::Relaxed) {
        // Release remote Win key if user alt-tabbed away or lost focus
        send_vk(0x5B, false);
    }

    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

fn send_vk(vk: u16, pressed: bool) {
    if let Ok(guard) = HOOK_TX.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.try_send(SessionMessage::KeyEvent { vk, pressed });
        }
    }
}

/// Handle to a background low-level Windows keyboard hook thread (`Send + Sync`).
/// Unhooks cleanly when dropped.
pub struct OsKeyHook {
    thread_id: Arc<AtomicU32>,
    tx: mpsc::Sender<SessionMessage>,
}

impl OsKeyHook {
    pub fn start(tx: mpsc::Sender<SessionMessage>, initial_enabled: bool) -> Self {
        OUR_PID.store(unsafe { GetCurrentProcessId() }, Ordering::Relaxed);
        CAPTURE_ENABLED.store(initial_enabled, Ordering::Relaxed);
        WIN_HELD.store(false, Ordering::Relaxed);
        *HOOK_TX.lock().unwrap() = Some(tx.clone());

        let thread_id = Arc::new(AtomicU32::new(0));
        let tid_c = Arc::clone(&thread_id);

        std::thread::spawn(move || unsafe {
            tid_c.store(GetCurrentThreadId(), Ordering::SeqCst);
            let Ok(hook) = SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(ll_keyboard_proc),
                HMODULE(std::ptr::null_mut()),
                0,
            ) else {
                return;
            };

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(hook);
        });

        Self { thread_id, tx }
    }

    pub fn set_enabled(&self, enabled: bool) {
        if enabled {
            *HOOK_TX.lock().unwrap() = Some(self.tx.clone());
        }
        CAPTURE_ENABLED.store(enabled, Ordering::Relaxed);
        if !enabled && WIN_HELD.swap(false, Ordering::Relaxed) {
            send_vk(0x5B, false);
        }
    }
}

impl Drop for OsKeyHook {
    fn drop(&mut self) {
        CAPTURE_ENABLED.store(false, Ordering::Relaxed);
        *HOOK_TX.lock().unwrap() = None;
        let tid = self.thread_id.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}
