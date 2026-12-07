use lapidesk_protocol::MouseBtn;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    MAP_VIRTUAL_KEY_TYPE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
};

fn send_single_input(input: INPUT) {
    crate::elevate::sync_thread_to_input_desktop();
    unsafe {
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

/// Moves the Windows cursor to normalized coordinates `(0.0..=1.0, 0.0..=1.0)` within the active
/// monitor/virtual-desktop region `(rx, ry, rw, rh)`. Works accurately across multi-monitor setups
/// including negative coordinates.
pub fn move_mouse_in_region(nx: f32, ny: f32, rx: i32, ry: i32, rw: u32, rh: u32) {
    let (vx, vy, vw, vh) = crate::capture::virtual_desktop_rect();
    let target_x = rx as f64 + (nx.clamp(0.0, 1.0) as f64) * (rw.saturating_sub(1) as f64);
    let target_y = ry as f64 + (ny.clamp(0.0, 1.0) as f64) * (rh.saturating_sub(1) as f64);

    let abs_x = (((target_x - vx as f64) * 65535.0) / (vw.saturating_sub(1).max(1) as f64))
        .round()
        .clamp(0.0, 65535.0) as i32;
    let abs_y = (((target_y - vy as f64) * 65535.0) / (vh.saturating_sub(1).max(1) as f64))
        .round()
        .clamp(0.0, 65535.0) as i32;

    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: abs_x,
                dy: abs_y,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    send_single_input(input);
}

pub fn mouse_button(button: MouseBtn, pressed: bool) {
    let flags: MOUSE_EVENT_FLAGS = match (button, pressed) {
        (MouseBtn::Left, true) => MOUSEEVENTF_LEFTDOWN,
        (MouseBtn::Left, false) => MOUSEEVENTF_LEFTUP,
        (MouseBtn::Right, true) => MOUSEEVENTF_RIGHTDOWN,
        (MouseBtn::Right, false) => MOUSEEVENTF_RIGHTUP,
        (MouseBtn::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
        (MouseBtn::Middle, false) => MOUSEEVENTF_MIDDLEUP,
    };
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    send_single_input(input);
}

pub fn mouse_wheel(delta_x: i32, delta_y: i32) {
    if delta_y != 0 {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: delta_y as u32,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        send_single_input(input);
    }
    if delta_x != 0 {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: delta_x as u32,
                    dwFlags: MOUSEEVENTF_HWHEEL,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        send_single_input(input);
    }
}

fn is_extended_vk(vk: u16) -> bool {
    matches!(
        vk,
        0x21..=0x28 // PageUp, PageDown, End, Home, Arrows
        | 0x2D..=0x2E // Insert, Delete
        | 0x5B..=0x5D // LWin, RWin, Apps
        | 0x6F // Divide
        | 0xA3 // RCtrl
        | 0xA5 // RAlt
    )
}

pub fn key_event(vk: u16, pressed: bool) {
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAP_VIRTUAL_KEY_TYPE(0)) as u16 };
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if !pressed {
        flags |= KEYEVENTF_KEYUP;
    }
    if is_extended_vk(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    send_single_input(input);
}

/// Presses a sequence of virtual keys down in order, holds briefly, then releases in reverse order.
/// Ideal for OS combos like Win+R, Win+Tab, Alt+Tab, Shift+Tab, Ctrl+Shift+Esc.
pub fn key_combo(vks: &[u16]) {
    if vks.is_empty() {
        return;
    }
    for &vk in vks {
        key_event(vk, true);
    }
    std::thread::sleep(std::time::Duration::from_millis(30));
    for &vk in vks.iter().rev() {
        key_event(vk, false);
    }
}

/// Injects Unicode characters (ideal for Spanish accents, ñ, symbols, etc.).
pub fn text_input(text: &str) {
    let mut inputs = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
    }
    if !inputs.is_empty() {
        unsafe {
            SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }
}
