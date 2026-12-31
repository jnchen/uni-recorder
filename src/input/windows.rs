//! Global low-level mouse and keyboard hooks. Callbacks only queue events;
//! accessibility hit-testing happens on the recorder thread.

use super::{InputEvent, InputHandle};
use crate::config::Shortcut;
use crate::model::{MouseButton, Point};
use crossbeam_channel::unbounded;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardState, MapVirtualKeyW, ToUnicode, VIRTUAL_KEY, MAPVK_VK_TO_VSC,
    VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_MOUSEHWHEEL,
};

static SENDER: OnceLock<crossbeam_channel::Sender<InputEvent>> = OnceLock::new();
static SWALLOW_UP: AtomicBool = AtomicBool::new(false);
static DEFERRED: Mutex<Option<(MouseButton, Point)>> = Mutex::new(None);
const REPLAY_MARK: usize = 0x554E_4952;

pub fn start(_record: Shortcut, _annotate: Shortcut) -> anyhow::Result<InputHandle> {
    let (tx, rx) = unbounded();
    SENDER
        .set(tx)
        .map_err(|_| anyhow::anyhow!("input hook already started"))?;
    thread::Builder::new()
        .name("uni-recorder-win-input".into())
        .spawn(|| unsafe {
            let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0)
                .expect("WH_MOUSE_LL");
            let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0)
                .expect("WH_KEYBOARD_LL");
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).into() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(mouse);
            let _ = UnhookWindowsHookEx(keyboard);
        })?;
    Ok(InputHandle { events: rx })
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let point = Point {
            x: info.pt.x,
            y: info.pt.y,
        };
        let msg = wparam.0 as u32;
        if info.dwExtraInfo == REPLAY_MARK {
            return CallNextHookEx(None, code, wparam, lparam);
        }
        let button_down = matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN);
        let button_up = matches!(msg, WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP);
        let hold = crate::input::recording_active() && crate::input::note_chord_held();
        if button_down && hold {
            let button = match msg {
                WM_RBUTTONDOWN => MouseButton::Right,
                WM_MBUTTONDOWN => MouseButton::Middle,
                _ => MouseButton::Left,
            };
            if let Ok(mut slot) = DEFERRED.lock() {
                *slot = Some((button, point));
            }
            SWALLOW_UP.store(true, Ordering::SeqCst);
            if let Some(tx) = SENDER.get() {
                let _ = tx.send(InputEvent::Button {
                    button,
                    pressed: true,
                    point,
                });
            }
            return LRESULT(1);
        }
        if button_up && SWALLOW_UP.swap(false, Ordering::SeqCst) {
            let button = match msg {
                WM_RBUTTONUP => MouseButton::Right,
                WM_MBUTTONUP => MouseButton::Middle,
                _ => MouseButton::Left,
            };
            if let Some(tx) = SENDER.get() {
                let _ = tx.send(InputEvent::Button {
                    button,
                    pressed: false,
                    point,
                });
            }
            return LRESULT(1);
        }
        let event = match msg {
            WM_LBUTTONDOWN => Some(InputEvent::Button {
                button: MouseButton::Left,
                pressed: true,
                point,
            }),
            WM_LBUTTONUP => Some(InputEvent::Button {
                button: MouseButton::Left,
                pressed: false,
                point,
            }),
            WM_RBUTTONDOWN => Some(InputEvent::Button {
                button: MouseButton::Right,
                pressed: true,
                point,
            }),
            WM_RBUTTONUP => Some(InputEvent::Button {
                button: MouseButton::Right,
                pressed: false,
                point,
            }),
            WM_MBUTTONDOWN => Some(InputEvent::Button {
                button: MouseButton::Middle,
                pressed: true,
                point,
            }),
            WM_MBUTTONUP => Some(InputEvent::Button {
                button: MouseButton::Middle,
                pressed: false,
                point,
            }),
            WM_MOUSEWHEEL => {
                let delta = ((info.mouseData >> 16) as i16) as i32;
                Some(InputEvent::Scroll {
                    delta_x: 0,
                    delta_y: delta / 120,
                    point,
                })
            }
            WM_MOUSEHWHEEL => {
                let delta = ((info.mouseData >> 16) as i16) as i32;
                Some(InputEvent::Scroll {
                    delta_x: delta / 120,
                    delta_y: 0,
                    point,
                })
            }
            _ => None,
        };
        if let Some(event) = event {
            if let Some(tx) = SENDER.get() {
                let _ = tx.send(event);
            }
        } else if let Some(tx) = SENDER.get() {
            // Motion is published only so annotation can lock the hovered element.
            // The engine never records motion as a step.
            let _ = tx.send(InputEvent::PointerMoved { point });
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        let pressed = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let released = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if pressed || released {
            let vk = VIRTUAL_KEY(info.vkCode as u16);
            let key = vk_name(info.vkCode);
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            let meta = GetKeyState(VK_LWIN.0 as i32) < 0 || GetKeyState(VK_RWIN.0 as i32) < 0;
            let text = if pressed && !ctrl && !alt && !meta {
                vk_text(info.vkCode)
            } else {
                None
            };
            if let Some(tx) = SENDER.get() {
                let _ = tx.send(InputEvent::Key {
                    key,
                    text,
                    pressed,
                    ctrl,
                    shift,
                    alt,
                    meta,
                });
            }
            let _ = vk;
            // Keep note keystrokes out of the application being annotated.
            if crate::input::annotation_capture() {
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

fn vk_name(vk: u32) -> String {
    match vk {
        0x08 => "BackSpace".into(),
        0x09 => "Tab".into(),
        0x0D => "Return".into(),
        0x10 => "Shift".into(),
        0x11 => "Control".into(),
        0x12 => "Alt".into(),
        0x1B => "Escape".into(),
        0x20 => "space".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2E => "Delete".into(),
        0x70 => "F1".into(),
        0x71 => "F2".into(),
        0x72 => "F3".into(),
        0x73 => "F4".into(),
        0x74 => "F5".into(),
        0x75 => "F6".into(),
        0x76 => "F7".into(),
        0x77 => "F8".into(),
        0x78 => "F9".into(),
        0x79 => "F10".into(),
        0x7A => "F11".into(),
        0x7B => "F12".into(),
        other if (0x30..=0x39).contains(&other) || (0x41..=0x5A).contains(&other) => {
            char::from_u32(other).unwrap_or('?').to_string()
        }
        0xA0 => "Shift_L".into(),
        0xA1 => "Shift_R".into(),
        0xA2 => "Control_L".into(),
        0xA3 => "Control_R".into(),
        0xA4 => "Alt_L".into(),
        0xA5 => "Alt_R".into(),
        0x5B => "Super_L".into(),
        0x5C => "Super_R".into(),
        other => format!("vk_{other:02X}"),
    }
}

/// Translate the virtual key with the active keyboard layout.
/// Low-level hooks can run before the key-down bit is visible, so the current
/// key is marked pressed before `ToUnicode`.
unsafe fn vk_text(vk: u32) -> Option<String> {
    let mut state = [0u8; 256];
    GetKeyboardState(&mut state).ok()?;
    if (vk as usize) < state.len() {
        state[vk as usize] |= 0x80;
    }
    let scan = MapVirtualKeyW(vk, MAPVK_VK_TO_VSC);
    let mut buf = [0u16; 8];
    let written = ToUnicode(vk, scan, Some(&state), &mut buf, 0);
    if written < 0 {
        // Dead key: call again so the keyboard state is not left pending.
        let _ = ToUnicode(vk, scan, Some(&state), &mut buf, 0);
        return None;
    }
    if written == 0 {
        return None;
    }
    let text = String::from_utf16_lossy(&buf[..written as usize]);
    if text.is_empty() || text.chars().all(|ch| ch.is_control()) {
        None
    } else {
        Some(text)
    }
}

pub fn discard_deferred_click() {
    if let Ok(mut slot) = DEFERRED.lock() {
        *slot = None;
    }
}

pub fn release_deferred_click() {
    let pending = DEFERRED.lock().ok().and_then(|mut slot| slot.take());
    let Some((button, point)) = pending else {
        return;
    };
    unsafe {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
            MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN,
            MOUSEEVENTF_RIGHTUP, MOUSEINPUT,
        };
        use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;
        let _ = SetCursorPos(point.x, point.y);
        let (down, up) = match button {
            MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
            MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
            _ => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        };
        let make = |flags| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: REPLAY_MARK,
                },
            },
        };
        let inputs = [make(down), make(up)];
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}
