use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateSolidBrush,
    DeleteDC, DeleteObject, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, EndPaint, FillRect,
    HFONT, InvalidateRect, PAINTSTRUCT, SRCCOPY, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetSystemMetrics, GetWindowLongPtrW, LoadCursorW, LoadIconW, PostMessageW, RegisterClassW,
    SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
    WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WNDCLASSW,
    WS_CAPTION, WS_MINIMIZEBOX, WS_SYSMENU,
};

const IDC_ARROW_ID: *const u16 = 32512 as *const u16;

use crate::config::{AppConfig, AppTheme};
use crate::icon::IconStyle;
use crate::tray::{
    TrayMode, WM_CONFIG_CHANGED, WM_SETTINGS_CLOSED, WM_SHOW_DASHBOARD, install_to_local_appdata,
    is_autostart_enabled, open_task_manager, set_autostart, to_wide,
};
use crate::ui_draw::{apply_dwm_style, draw_logo, draw_round_rect, draw_text, make_font, pt_in_rect};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Theme(AppTheme),
    Mode(TrayMode),
    Style(IconStyle),
    Interval(u32),
    ToggleNet,
    ToggleAlerts,
    Threshold(u8),
    ToggleAuto,
    Install,
    OpenTaskmgr,
    OpenDash,
    Close,
}

struct HitItem {
    rect: RECT,
    action: Action,
}

struct UiState {
    parent_hwnd: HWND,
    cfg: AppConfig,
    font_title: HFONT,
    font_sub: HFONT,
    font_sec: HFONT,
    font_body: HFONT,
    hits: Vec<HitItem>,
    hover_idx: Option<usize>,
    installed_ok: bool,
}

pub struct SettingsWindow {
    hwnd: HWND,
    state: Box<UiState>,
}

impl SettingsWindow {
    pub fn new(parent_hwnd: HWND, cfg: AppConfig) -> Option<Self> {
        unsafe {
            let hinst = GetModuleHandleW(null());
            let cls = to_wide("RocaMonitorSettingsModernClass");
            let hicon = LoadIconW(hinst, 1 as *const u16);

            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(settings_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: hicon,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW_ID),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: cls.as_ptr(),
            };
            RegisterClassW(&wc);

            let win_w = 436;
            let win_h = 588;
            let sx = GetSystemMetrics(SM_CXSCREEN);
            let sy = GetSystemMetrics(SM_CYSCREEN);
            let x = if sx > win_w { (sx - win_w) / 2 } else { CW_USEDEFAULT };
            let y = if sy > win_h { (sy - win_h) / 2 } else { CW_USEDEFAULT };

            let title = to_wide("RocaMonitor — Configuración");
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let hwnd = CreateWindowExW(
                0,
                cls.as_ptr(),
                title.as_ptr(),
                style,
                x,
                y,
                win_w,
                win_h,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }

            apply_dwm_style(hwnd, cfg.theme.is_dark());

            let mut state = Box::new(UiState {
                parent_hwnd,
                cfg,
                font_title: make_font(19, true),
                font_sub: make_font(12, false),
                font_sec: make_font(12, true),
                font_body: make_font(13, false),
                hits: Vec::new(),
                hover_idx: None,
                installed_ok: false,
            });

            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut UiState) as isize);

            Some(Self { hwnd, state })
        }
    }

    pub fn show(&mut self, cfg: &AppConfig) {
        self.sync_from_config(cfg);
        unsafe {
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
        }
    }

    pub fn sync_from_config(&mut self, cfg: &AppConfig) {
        self.state.cfg = *cfg;
        apply_dwm_style(self.hwnd, cfg.theme.is_dark());
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DeleteObject(self.state.font_title);
            DeleteObject(self.state.font_sub);
            DeleteObject(self.state.font_sec);
            DeleteObject(self.state.font_body);
        }
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut UiState;

    match msg {
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            return 0;
        }
        WM_ERASEBKGND => return 1,
        WM_MOUSEMOVE if !ptr.is_null() => {
            let state = unsafe { &mut *ptr };
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let found = state.hits.iter().position(|h| pt_in_rect(&h.rect, x, y));
            if found != state.hover_idx {
                state.hover_idx = found;
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            return 0;
        }
        WM_LBUTTONUP if !ptr.is_null() => {
            let state = unsafe { &mut *ptr };
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            if let Some(hit) = state.hits.iter().find(|h| pt_in_rect(&h.rect, x, y)) {
                match hit.action {
                    Action::Theme(t) => {
                        state.cfg.theme = t;
                        apply_dwm_style(hwnd, t.is_dark());
                        state.cfg.save();
                        unsafe { PostMessageW(state.parent_hwnd, WM_CONFIG_CHANGED, 0, 0) };
                    }
                    Action::Mode(m) => {
                        state.cfg.mode = m;
                        state.cfg.save();
                        unsafe { PostMessageW(state.parent_hwnd, WM_CONFIG_CHANGED, 0, 0) };
                    }
                    Action::Style(s) => {
                        state.cfg.style = s;
                        state.cfg.save();
                        unsafe { PostMessageW(state.parent_hwnd, WM_CONFIG_CHANGED, 0, 0) };
                    }
                    Action::Interval(ms) => {
                        state.cfg.interval_ms = ms;
                        state.cfg.save();
                        unsafe { PostMessageW(state.parent_hwnd, WM_CONFIG_CHANGED, 0, 0) };
                    }
                    Action::ToggleNet => {
                        state.cfg.show_net = !state.cfg.show_net;
                        state.cfg.save();
                        unsafe { PostMessageW(state.parent_hwnd, WM_CONFIG_CHANGED, 0, 0) };
                    }
                    Action::ToggleAlerts => {
                        state.cfg.alerts_enabled = !state.cfg.alerts_enabled;
                        state.cfg.save();
                        unsafe { PostMessageW(state.parent_hwnd, WM_CONFIG_CHANGED, 0, 0) };
                    }
                    Action::Threshold(th) => {
                        state.cfg.alert_threshold = th;
                        state.cfg.save();
                        unsafe { PostMessageW(state.parent_hwnd, WM_CONFIG_CHANGED, 0, 0) };
                    }
                    Action::ToggleAuto => {
                        set_autostart(!is_autostart_enabled());
                    }
                    Action::Install => {
                        if install_to_local_appdata().is_some() {
                            state.installed_ok = true;
                        }
                    }
                    Action::OpenTaskmgr => open_task_manager(),
                    Action::OpenDash => {
                        unsafe { PostMessageW(state.parent_hwnd, WM_SHOW_DASHBOARD, 0, 0) };
                    }
                    Action::Close => {
                        unsafe { DestroyWindow(hwnd) };
                        return 0;
                    }
                }
                unsafe { InvalidateRect(hwnd, null(), 0) };
            }
            return 0;
        }
        WM_PAINT if !ptr.is_null() => {
            let state = unsafe { &mut *ptr };
            unsafe { paint_settings(hwnd, state) };
            return 0;
        }
        WM_DESTROY => {
            if !ptr.is_null() {
                let state = unsafe { &*ptr };
                unsafe { PostMessageW(state.parent_hwnd, WM_SETTINGS_CLOSED, 0, 0) };
            }
            return 0;
        }
        _ => {}
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe fn paint_settings(hwnd: HWND, state: &mut UiState) {
    let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(hwnd, &mut client) };
    let w = client.right - client.left;
    let h = client.bottom - client.top;

    let mem_dc = unsafe { CreateCompatibleDC(hdc) };
    let mem_bmp = unsafe { CreateCompatibleBitmap(hdc, w, h) };
    let old_bmp = unsafe { SelectObject(mem_dc, mem_bmp) };

    let pal = state.cfg.theme.palette();
    let bg_brush = unsafe { CreateSolidBrush(pal.bg) };
    unsafe { FillRect(mem_dc, &client, bg_brush) };
    unsafe { DeleteObject(bg_brush) };

    state.hits.clear();

    // Header con logo
    draw_logo(mem_dc, 18, 16, 40, &pal);
    draw_text(
        mem_dc,
        "RocaMonitor",
        RECT { left: 68, top: 15, right: w - 18, bottom: 38 },
        pal.text,
        state.font_title,
        DT_LEFT | DT_SINGLELINE,
    );
    draw_text(
        mem_dc,
        "Monitor nativo de sistema • Personalización",
        RECT { left: 68, top: 38, right: w - 18, bottom: 56 },
        pal.muted,
        state.font_sub,
        DT_LEFT | DT_SINGLELINE,
    );

    let mut y = 70;
    let pad = 18;
    let cw = w - pad * 2;

    // Helper para dibujar botón pill
    let mut add_pill = |r: RECT, label: &str, active: bool, action: Action| {
        let idx = state.hits.len();
        let hovered = state.hover_idx == Some(idx);
        let fill = if active {
            pal.accent
        } else if hovered {
            pal.card_hover
        } else {
            pal.card
        };
        let fg = if active { pal.accent_text } else { pal.text };
        let border = if active { None } else { Some(pal.border) };
        draw_round_rect(mem_dc, r, 10, fill, border);
        draw_text(
            mem_dc,
            label,
            r,
            fg,
            state.font_body,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        state.hits.push(HitItem { rect: r, action });
    };

    // 1. Tema
    draw_text(
        mem_dc,
        "TEMA VISUAL",
        RECT { left: pad, top: y, right: w - pad, bottom: y + 18 },
        pal.muted,
        state.font_sec,
        DT_LEFT | DT_SINGLELINE,
    );
    y += 22;
    let themes = [
        AppTheme::SlateDark,
        AppTheme::MidnightPurple,
        AppTheme::EmeraldDark,
        AppTheme::CleanLight,
    ];
    let tw = (cw - 18) / 4;
    for (i, t) in themes.iter().enumerate() {
        let x = pad + (i as i32) * (tw + 6);
        add_pill(
            RECT { left: x, top: y, right: x + tw, bottom: y + 32 },
            t.name(),
            state.cfg.theme == *t,
            Action::Theme(*t),
        );
    }
    y += 46;

    // 2. Modo de bandeja
    draw_text(
        mem_dc,
        "ICONOS EN LA BANDEJA",
        RECT { left: pad, top: y, right: w - pad, bottom: y + 18 },
        pal.muted,
        state.font_sec,
        DT_LEFT | DT_SINGLELINE,
    );
    y += 22;
    let mw = (cw - 8) / 2;
    add_pill(
        RECT { left: pad, top: y, right: pad + mw, bottom: y + 32 },
        "2 iconos (CPU + RAM)",
        state.cfg.mode == TrayMode::TwoIcons,
        Action::Mode(TrayMode::TwoIcons),
    );
    add_pill(
        RECT { left: pad + mw + 8, top: y, right: w - pad, bottom: y + 32 },
        "1 icono (Barras)",
        state.cfg.mode == TrayMode::OneCombined,
        Action::Mode(TrayMode::OneCombined),
    );
    y += 46;

    // 3. Estilo de dígitos
    draw_text(
        mem_dc,
        "ESTILO DE DÍGITOS",
        RECT { left: pad, top: y, right: w - pad, bottom: y + 18 },
        pal.muted,
        state.font_sec,
        DT_LEFT | DT_SINGLELINE,
    );
    y += 22;
    add_pill(
        RECT { left: pad, top: y, right: pad + mw, bottom: y + 32 },
        "Pixel / Minecraft",
        state.cfg.style == IconStyle::Pixel,
        Action::Style(IconStyle::Pixel),
    );
    add_pill(
        RECT { left: pad + mw + 8, top: y, right: w - pad, bottom: y + 32 },
        "Blanco + Barra",
        state.cfg.style == IconStyle::Bar,
        Action::Style(IconStyle::Bar),
    );
    y += 46;

    // 4. Intervalo
    draw_text(
        mem_dc,
        "INTERVALO DE ACTUALIZACIÓN",
        RECT { left: pad, top: y, right: w - pad, bottom: y + 18 },
        pal.muted,
        state.font_sec,
        DT_LEFT | DT_SINGLELINE,
    );
    y += 22;
    let iw = (cw - 16) / 3;
    for (i, (ms, lbl)) in [(1000, "1 seg"), (1500, "1.5 seg"), (3000, "3 seg")]
        .iter()
        .enumerate()
    {
        let x = pad + (i as i32) * (iw + 8);
        add_pill(
            RECT { left: x, top: y, right: x + iw, bottom: y + 30 },
            lbl,
            state.cfg.interval_ms == *ms,
            Action::Interval(*ms),
        );
    }
    y += 44;

    // 5. Opciones (2x2 toggles)
    draw_text(
        mem_dc,
        "MÉTRICAS Y SISTEMA",
        RECT { left: pad, top: y, right: w - pad, bottom: y + 18 },
        pal.muted,
        state.font_sec,
        DT_LEFT | DT_SINGLELINE,
    );
    y += 22;
    let auto_on = is_autostart_enabled();
    let toggles = [
        ("Red en tooltip", state.cfg.show_net, Action::ToggleNet),
        ("Alertas activas", state.cfg.alerts_enabled, Action::ToggleAlerts),
        ("Iniciar con Windows", auto_on, Action::ToggleAuto),
    ];
    for (i, (lbl, on, act)) in toggles.iter().enumerate() {
        let col_i = (i % 2) as i32;
        let row_i = (i / 2) as i32;
        let x = pad + col_i * (mw + 8);
        let ty = y + row_i * 38;
        let w_btn = if i == 2 { cw } else { mw };
        let text = if *on {
            format!("✓  {}", lbl)
        } else {
            format!("○  {}", lbl)
        };
        add_pill(
            RECT { left: x, top: ty, right: x + w_btn, bottom: ty + 32 },
            &text,
            *on,
            *act,
        );
    }
    y += 84;

    // 6. Umbral de alerta
    draw_text(
        mem_dc,
        "UMBRAL DE ALERTA",
        RECT { left: pad, top: y, right: w - pad, bottom: y + 18 },
        pal.muted,
        state.font_sec,
        DT_LEFT | DT_SINGLELINE,
    );
    y += 22;
    for (i, (th, lbl)) in [(70u8, "70%"), (80u8, "80%"), (90u8, "90%")]
        .iter()
        .enumerate()
    {
        let x = pad + (i as i32) * (iw + 8);
        add_pill(
            RECT { left: x, top: y, right: x + iw, bottom: y + 30 },
            lbl,
            state.cfg.alert_threshold == *th,
            Action::Threshold(*th),
        );
    }

    // Footer buttons
    let fy = h - 48;
    let bw1 = 152;
    let bw2 = 96;
    let bw3 = 72;
    let bw4 = w - pad * 2 - bw1 - bw2 - bw3 - 18;
    add_pill(
        RECT { left: pad, top: fy, right: pad + bw1, bottom: fy + 32 },
        "Admin. tareas",
        false,
        Action::OpenTaskmgr,
    );
    add_pill(
        RECT { left: pad + bw1 + 6, top: fy, right: pad + bw1 + 6 + bw2, bottom: fy + 32 },
        "Panel rápido",
        false,
        Action::OpenDash,
    );
    add_pill(
        RECT {
            left: pad + bw1 + bw2 + 12,
            top: fy,
            right: pad + bw1 + bw2 + 12 + bw3,
            bottom: fy + 32,
        },
        if state.installed_ok { "✓ AppData" } else { "Instalar" },
        state.installed_ok,
        Action::Install,
    );
    add_pill(
        RECT { left: w - pad - bw4, top: fy, right: w - pad, bottom: fy + 32 },
        "Cerrar",
        false,
        Action::Close,
    );

    unsafe {
        BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bmp);
        DeleteObject(mem_bmp);
        DeleteDC(mem_dc);
        EndPaint(hwnd, &ps);
    }
}
