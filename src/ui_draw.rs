use std::collections::VecDeque;
use std::ffi::c_void;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CreateFontW, CreatePen, CreateSolidBrush, DEFAULT_CHARSET, DeleteObject,
    DrawTextW, HFONT, LineTo, MoveToEx, PS_SOLID, RoundRect, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};

use crate::config::ThemePalette;
use crate::tray::to_wide;

const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWCP_ROUND: u32 = 2;

pub fn apply_dwm_style(hwnd: HWND, dark: bool) {
    unsafe {
        let dark_val: i32 = if dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const i32 as *const c_void,
            4,
        );
        let corner: u32 = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const u32 as *const c_void,
            4,
        );
    }
}

pub fn make_font(size_px: i32, bold: bool) -> HFONT {
    let name = to_wide("Segoe UI");
    unsafe {
        CreateFontW(
            -size_px,
            0,
            0,
            0,
            if bold { 600 } else { 400 },
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            name.as_ptr(),
        )
    }
}

pub fn draw_round_rect(
    hdc: *mut c_void,
    r: RECT,
    radius: i32,
    fill_col: u32,
    border_col: Option<u32>,
) {
    unsafe {
        let brush = CreateSolidBrush(fill_col);
        let pen = match border_col {
            Some(bc) => CreatePen(PS_SOLID as i32, 1, bc),
            None => CreatePen(PS_SOLID as i32, 1, fill_col),
        };
        let old_b = SelectObject(hdc, brush);
        let old_p = SelectObject(hdc, pen);
        RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius, radius);
        SelectObject(hdc, old_b);
        SelectObject(hdc, old_p);
        DeleteObject(brush);
        DeleteObject(pen);
    }
}

pub fn draw_text(
    hdc: *mut c_void,
    text: &str,
    r: RECT,
    color: u32,
    font: HFONT,
    flags: u32,
) {
    let mut wide = to_wide(text);
    wide.pop(); // sin NUL para DrawTextW con len explícito
    let mut rect = r;
    unsafe {
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, color);
        let old_f = if !font.is_null() {
            SelectObject(hdc, font)
        } else {
            std::ptr::null_mut()
        };
        DrawTextW(hdc, wide.as_ptr(), wide.len() as i32, &mut rect, flags);
        if !old_f.is_null() {
            SelectObject(hdc, old_f);
        }
    }
}

pub fn draw_logo(hdc: *mut c_void, x: i32, y: i32, size: i32, pal: &ThemePalette) {
    let outer = RECT {
        left: x,
        top: y,
        right: x + size,
        bottom: y + size,
    };
    draw_round_rect(hdc, outer, size / 3, 0x00_2A_17_0F, Some(pal.border));

    let pad = size / 5;
    let bar_w = (size - pad * 2) / 4;
    let gap = (size - pad * 2 - bar_w * 3) / 2;
    let bottom = y + size - pad;
    let max_h = size - pad * 2;

    let bars = [
        (0, (max_h * 72) / 100, pal.cpu_col),
        (1, (max_h * 48) / 100, pal.ram_col),
        (2, (max_h * 86) / 100, pal.gpu_col),
    ];

    for (i, h, col) in bars {
        let bx = x + pad + (i * (bar_w + gap));
        let track = RECT {
            left: bx,
            top: y + pad,
            right: bx + bar_w,
            bottom,
        };
        draw_round_rect(hdc, track, 3, 0x00_3B_29_1E, None);

        let fill = RECT {
            left: bx,
            top: bottom - h,
            right: bx + bar_w,
            bottom,
        };
        draw_round_rect(hdc, fill, 3, col, None);
    }
}

pub fn draw_sparkline(
    hdc: *mut c_void,
    r: RECT,
    values: &VecDeque<u8>,
    line_col: u32,
) {
    if values.len() < 2 {
        return;
    }
    let w = (r.right - r.left).max(1);
    let h = (r.bottom - r.top).max(1);
    let n = values.len();

    unsafe {
        let pen = CreatePen(PS_SOLID as i32, 2, line_col);
        let old_p = SelectObject(hdc, pen);

        for (i, &v) in values.iter().enumerate() {
            let px = r.left + (i as i32 * w) / ((n - 1) as i32);
            let py = r.bottom - ((v.min(100) as i32 * h) / 100);
            if i == 0 {
                MoveToEx(hdc, px, py, std::ptr::null_mut());
            } else {
                LineTo(hdc, px, py);
            }
        }

        SelectObject(hdc, old_p);
        DeleteObject(pen);
    }
}

pub fn pt_in_rect(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}
