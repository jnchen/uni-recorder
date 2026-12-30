//! Click-through highlight border around the hovered element.
//!
//! On Windows this is a native popup clipped to the border, so it stays
//! transparent. An egui child viewport was showing an opaque black rectangle.

#[cfg(windows)]
mod win {
    use std::sync::Mutex;
    use windows::core::{w, BOOL};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CombineRgn, CreateRectRgn, CreateSolidBrush, DeleteObject, EndPaint, FillRect,
        SetWindowRgn, HGDIOBJ, PAINTSTRUCT, RGN_DIFF,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, RegisterClassW, SetWindowPos, ShowWindow, HMENU,
        HWND_TOPMOST, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    static HWND_SLOT: Mutex<isize> = Mutex::new(0);

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == windows::Win32::UI::WindowsAndMessaging::WM_PAINT {
            let mut paint = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut paint);
            let brush = CreateSolidBrush(COLORREF(0x00EB6325)); // RGB(37, 99, 235)
            let rect = RECT {
                left: 0,
                top: 0,
                right: 10000,
                bottom: 10000,
            };
            FillRect(hdc, &rect, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
            let _ = EndPaint(hwnd, &paint);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe fn ensure_window() -> Option<HWND> {
        let mut slot = HWND_SLOT.lock().ok()?;
        if *slot != 0 {
            return Some(HWND(*slot as *mut _));
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            lpszClassName: w!("UniRecorderHighlight"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_TRANSPARENT
                | WS_EX_LAYERED,
            w!("UniRecorderHighlight"),
            w!("Uni-Recorder highlight"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None::<HMENU>,
            None,
            None,
        )
        .ok()?;
        let _ = windows::Win32::UI::WindowsAndMessaging::SetLayeredWindowAttributes(
            hwnd,
            COLORREF(0),
            255,
            windows::Win32::UI::WindowsAndMessaging::LWA_ALPHA,
        );
        *slot = hwnd.0 as isize;
        Some(hwnd)
    }

    pub fn show(x: i32, y: i32, width: i32, height: i32) {
        if width < 4 || height < 4 {
            hide();
            return;
        }
        unsafe {
            let Some(hwnd) = ensure_window() else {
                return;
            };
            let border = 3;
            let outer = CreateRectRgn(0, 0, width, height);
            let inner = CreateRectRgn(
                border,
                border,
                (width - border).max(border),
                (height - border).max(border),
            );
            let frame = CreateRectRgn(0, 0, 0, 0);
            CombineRgn(Some(frame), Some(outer), Some(inner), RGN_DIFF);
            let _ = DeleteObject(HGDIOBJ(outer.0));
            let _ = DeleteObject(HGDIOBJ(inner.0));
            SetWindowRgn(hwnd, Some(frame), true);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }

    pub fn hide() {
        unsafe {
            if let Ok(slot) = HWND_SLOT.lock() {
                if *slot != 0 {
                    let _ = ShowWindow(HWND(*slot as *mut _), SW_HIDE);
                }
            }
        }
    }
}

pub fn show_border(x: i32, y: i32, width: i32, height: i32) {
    #[cfg(windows)]
    win::show(x, y, width, height);
    #[cfg(not(windows))]
    {
        let _ = (x, y, width, height);
    }
}

pub fn hide_border() {
    #[cfg(windows)]
    win::hide();
}
