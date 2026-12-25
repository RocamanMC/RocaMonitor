use std::collections::VecDeque;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateSolidBrush,
    DeleteDC, DeleteObject, DT_CENTER, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, EndPaint,
    FillRect, HFONT, InvalidateRect, PAINTSTRUCT, SRCCOPY, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetWindowLongPtrW, IsWindowVisible, LoadCursorW, LoadIconW, PostMessageW, RegisterClassW,
    SPI_GETWORKAREA, SW_SHOW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_PAINT, WNDCLASSW, WS_CAPTION, WS_EX_TOPMOST, WS_SYSMENU,
};

use crate::config::AppConfig;
use crate::metrics::{
    DiskInfo, GpuSampler, GpuStats, MetricsHistory, SystemMetrics, TopProcess, read_fixed_disks,
    read_top_processes,
};
use crate::tray::{
    WM_DASHBOARD_CLOSED, WM_SHOW_SETTINGS, copy_summary_to_clipboard, format_rate,
    open_resource_monitor, open_task_manager, to_wide,
};
use crate::ui_draw::{
    apply_dwm_style, draw_logo, draw_round_rect, draw_sparkline, draw_text, make_font, pt_in_rect,
};

const IDC_ARROW_ID: *const u16 = 32512 as *const u16;

#[derive(Clone, Copy)]
enum DashAction {
    Taskmgr,
    Resmon,
    Copy,
    Settings,
    CoreTemp,
}

struct DashHit {
    rect: RECT,
    action: DashAction,
}

fn calc_dash_height(has_gpu: bool, disk_count: usize) -> i32 {
    let mut h = 438;
    if has_gpu {
        h += 56;
    }
    if disk_count > 0 {
        h += 26 + (disk_count as i32) * 18 + 10;
    }
    h
}

struct DashState {
    parent_hwnd: HWND,
    cfg: AppConfig,
    metrics: SystemMetrics,
    gpu_sampler: Option<GpuSampler>,
    gpu: Option<GpuStats>,
    disks: Vec<DiskInfo>,
    cpu_hist: VecDeque<u8>,
    ram_hist: VecDeque<u8>,
    top_procs: Vec<TopProcess>,
    font_title: HFONT,
    font_big: HFONT,
    font_sec: HFONT,
    font_body: HFONT,
    hits: Vec<DashHit>,
    hover_idx: Option<usize>,
}

pub struct DashboardWindow {
    hwnd: HWND,
    state: Box<DashState>,
}

impl DashboardWindow {
    pub fn new(parent_hwnd: HWND, cfg: AppConfig, initial: SystemMetrics) -> Option<Self> {
        unsafe {
            let hinst = GetModuleHandleW(null());
            let cls = to_wide("RocaMonitorDashboardClass");
            let hicon = LoadIconW(hinst, 1 as *const u16);

            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(dash_wnd_proc),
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

            let gpu_sampler = GpuSampler::new();
            let initial_gpu = gpu_sampler.as_ref().and_then(|s| s.sample());
            let initial_disks = read_fixed_disks();
            let win_w = 368;
            let win_h = calc_dash_height(gpu_sampler.is_some(), initial_disks.len());
            let mut work = RECT {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 720,
            };
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut RECT as *mut _, 0);
            let x = work.right - win_w - 14;
            let y = work.bottom - win_h - 14;

            let title = to_wide("RocaMonitor — Panel en vivo");
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                cls.as_ptr(),
                title.as_ptr(),
                WS_CAPTION | WS_SYSMENU,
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

            let mut state = Box::new(DashState {
                parent_hwnd,
                cfg,
                metrics: initial,
                gpu_sampler,
                gpu: initial_gpu,
                disks: initial_disks,
                cpu_hist: VecDeque::new(),
                ram_hist: VecDeque::new(),
                top_procs: Vec::new(),
                font_title: make_font(16, true),
                font_big: make_font(22, true),
                font_sec: make_font(11, true),
                font_body: make_font(12, false),
                hits: Vec::new(),
                hover_idx: None,
            });

            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut DashState) as isize);

            Some(Self { hwnd, state })
        }
    }

    pub fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd) != 0 }
    }

    pub fn show(&mut self, cfg: &AppConfig, m: SystemMetrics, hist: &MetricsHistory) {
        self.update_data(cfg, m, hist, true);
        unsafe {
            let mut work = RECT {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 720,
            };
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut RECT as *mut _, 0);
            let win_h = calc_dash_height(self.state.gpu_sampler.is_some(), self.state.disks.len());
            SetWindowPos(
                self.hwnd,
                null_mut(),
                work.right - 368 - 14,
                work.bottom - win_h - 14,
                0,
                0,
                0x0001 | 0x0004, // SWP_NOSIZE | SWP_NOZORDER
            );
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
        }
    }

    pub fn update_data(
        &mut self,
        cfg: &AppConfig,
        m: SystemMetrics,
        hist: &MetricsHistory,
        force_procs: bool,
    ) {
        let visible = self.is_visible();
        if !visible && !force_procs {
            return;
        }
        self.state.cfg = *cfg;
        self.state.metrics = m;
        self.state.gpu = self.state.gpu_sampler.as_ref().and_then(|s| s.sample());
        self.state.disks = read_fixed_disks();
        self.state.cpu_hist = hist.cpu.clone();
        self.state.ram_hist = hist.ram.clone();
        self.state.top_procs = read_top_processes(3);
        apply_dwm_style(self.hwnd, cfg.theme.is_dark());
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }
}

impl Drop for DashboardWindow {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DeleteObject(self.state.font_title);
            DeleteObject(self.state.font_big);
            DeleteObject(self.state.font_sec);
            DeleteObject(self.state.font_body);
        }
    }
}

unsafe extern "system" fn dash_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut DashState;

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
                    DashAction::Taskmgr => open_task_manager(),
                    DashAction::Resmon => open_resource_monitor(),
                    DashAction::Copy => copy_summary_to_clipboard(hwnd, state.metrics),
                    DashAction::Settings => {
                        unsafe { PostMessageW(state.parent_hwnd, WM_SHOW_SETTINGS, 0, 0) };
                    }
                    DashAction::CoreTemp => {
                        let op = to_wide("open");
                        let url = to_wide("https://www.alcpu.com/CoreTemp/");
                        unsafe {
                            ShellExecuteW(
                                null_mut(),
                                op.as_ptr(),
                                url.as_ptr(),
                                null(),
                                null(),
                                SW_SHOW,
                            );
                        }
                    }
                }
            }
            return 0;
        }
        WM_PAINT if !ptr.is_null() => {
            let state = unsafe { &mut *ptr };
            unsafe { paint_dash(hwnd, state) };
            return 0;
        }
        WM_DESTROY => {
            if !ptr.is_null() {
                let state = unsafe { &*ptr };
                unsafe { PostMessageW(state.parent_hwnd, WM_DASHBOARD_CLOSED, 0, 0) };
            }
            return 0;
        }
        _ => {}
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe fn paint_dash(hwnd: HWND, state: &mut DashState) {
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
    let pad = 14;
    let cw = w - pad * 2;
    let m = state.metrics;

    // Header
    draw_logo(mem_dc, pad, 12, 30, &pal);
    draw_text(
        mem_dc,
        "Panel en vivo",
        RECT { left: pad + 38, top: 14, right: w - pad, bottom: 38 },
        pal.text,
        state.font_title,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );

    // Card CPU + Sparkline
    let mut y = 52;
    let card_h = 74;
    draw_round_rect(
        mem_dc,
        RECT { left: pad, top: y, right: w - pad, bottom: y + card_h },
        10,
        pal.card,
        Some(pal.border),
    );
    draw_text(
        mem_dc,
        "CPU",
        RECT { left: pad + 12, top: y + 8, right: pad + 50, bottom: y + 24 },
        pal.muted,
        state.font_sec,
        DT_LEFT | DT_SINGLELINE,
    );
    let ct_rect = RECT {
        left: pad + 12,
        top: y + card_h - 19,
        right: pad + 112,
        bottom: y + card_h - 4,
    };
    let ct_hovered = state.hover_idx == Some(state.hits.len());
    draw_text(
        mem_dc,
        "Temp? Core Temp ↗",
        ct_rect,
        if ct_hovered { pal.accent } else { pal.muted },
        state.font_sec,
        DT_LEFT | DT_SINGLELINE,
    );
    state.hits.push(DashHit {
        rect: ct_rect,
        action: DashAction::CoreTemp,
    });
    draw_text(
        mem_dc,
        &format!("{}%", m.cpu_percent),
        RECT { left: pad + 12, top: y + 23, right: pad + 110, bottom: y + 54 },
        pal.cpu_col,
        state.font_big,
        DT_LEFT | DT_SINGLELINE,
    );
    draw_sparkline(
        mem_dc,
        RECT { left: pad + 110, top: y + 14, right: w - pad - 12, bottom: y + card_h - 12 },
        &state.cpu_hist,
        pal.cpu_col,
    );
    y += card_h + 10;

    // Card RAM + Sparkline
    draw_round_rect(
        mem_dc,
        RECT { left: pad, top: y, right: w - pad, bottom: y + card_h },
        10,
        pal.card,
        Some(pal.border),
    );
    draw_text(
        mem_dc,
        &format!("RAM ({:.1} / {:.1} GB)", m.ram_used_gb, m.ram_total_gb),
        RECT { left: pad + 12, top: y + 8, right: pad + 180, bottom: y + 24 },
        pal.muted,
        state.font_sec,
        DT_LEFT | DT_SINGLELINE,
    );
    draw_text(
        mem_dc,
        &format!("{}%", m.ram_percent),
        RECT { left: pad + 12, top: y + 26, right: pad + 120, bottom: y + 60 },
        pal.ram_col,
        state.font_big,
        DT_LEFT | DT_SINGLELINE,
    );
    draw_sparkline(
        mem_dc,
        RECT { left: pad + 110, top: y + 14, right: w - pad - 12, bottom: y + card_h - 12 },
        &state.ram_hist,
        pal.ram_col,
    );
    y += card_h + 10;

    // Card GPU (solo si hay NVIDIA disponible)
    let mini_h = 46;
    if let Some(gpu) = state.gpu {
        draw_round_rect(
            mem_dc,
            RECT { left: pad, top: y, right: w - pad, bottom: y + mini_h },
            10,
            pal.card,
            Some(pal.border),
        );
        draw_text(
            mem_dc,
            "GPU",
            RECT { left: pad + 12, top: y, right: pad + 60, bottom: y + mini_h },
            pal.muted,
            state.font_sec,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let temp_col = match gpu.temp_c {
            Some(t) if t >= 80 => 0x00_44_44_EF,
            Some(t) if t >= 65 => 0x00_0B_9E_F5,
            Some(_) => pal.gpu_col,
            None => pal.muted,
        };
        let gpu_info = if gpu.vram_total_gb > 0.0 {
            format!(
                "{}%  ·  {:.1}/{:.1}G",
                gpu.util_percent, gpu.vram_used_gb, gpu.vram_total_gb
            )
        } else {
            format!("{}%", gpu.util_percent)
        };
        draw_text(
            mem_dc,
            &gpu_info,
            RECT { left: pad + 60, top: y, right: w - pad - 68, bottom: y + mini_h },
            pal.text,
            state.font_body,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
        );
        let temp_txt = match gpu.temp_c {
            Some(t) => format!("{}°C", t),
            None => "--".to_string(),
        };
        draw_text(
            mem_dc,
            &temp_txt,
            RECT { left: w - pad - 64, top: y, right: w - pad - 12, bottom: y + mini_h },
            temp_col,
            state.font_title,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
        );
        y += mini_h + 10;
    }

    // Card Red en vivo
    draw_round_rect(
        mem_dc,
        RECT { left: pad, top: y, right: w - pad, bottom: y + mini_h },
        10,
        pal.card,
        Some(pal.border),
    );
    draw_text(
        mem_dc,
        "RED",
        RECT { left: pad + 12, top: y, right: pad + 80, bottom: y + mini_h },
        pal.muted,
        state.font_sec,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    let net_txt = format!(
        "↓ {}   ↑ {}",
        format_rate(m.net_down_kbps),
        format_rate(m.net_up_kbps)
    );
    draw_text(
        mem_dc,
        &net_txt,
        RECT { left: pad + 70, top: y, right: w - pad - 12, bottom: y + mini_h },
        pal.text,
        state.font_body,
        DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
    );
    y += mini_h + 10;

    // Discos locales
    if !state.disks.is_empty() {
        let disk_h = 26 + (state.disks.len() as i32) * 18;
        draw_round_rect(
            mem_dc,
            RECT { left: pad, top: y, right: w - pad, bottom: y + disk_h },
            10,
            pal.card,
            Some(pal.border),
        );
        draw_text(
            mem_dc,
            "DISCOS",
            RECT { left: pad + 12, top: y + 6, right: w - pad - 12, bottom: y + 22 },
            pal.muted,
            state.font_sec,
            DT_LEFT | DT_SINGLELINE,
        );
        for (i, d) in state.disks.iter().enumerate() {
            let dy = y + 24 + (i as i32) * 18;
            draw_text(
                mem_dc,
                &format!("Disco {}:", d.letter),
                RECT { left: pad + 12, top: dy, right: pad + 90, bottom: dy + 17 },
                pal.text,
                state.font_body,
                DT_LEFT | DT_SINGLELINE,
            );
            let col = if d.used_percent >= 90 {
                0x00_44_44_EF
            } else if d.used_percent >= 80 {
                0x00_0B_9E_F5
            } else {
                pal.muted
            };
            draw_text(
                mem_dc,
                &format!("{:.0} / {:.0} GB libres ({}%)", d.free_gb, d.total_gb, d.used_percent),
                RECT { left: pad + 85, top: dy, right: w - pad - 12, bottom: dy + 17 },
                col,
                state.font_body,
                DT_RIGHT | DT_SINGLELINE,
            );
        }
        y += disk_h + 10;
    }

    // Top 3 procesos por RAM
    let proc_h = 84;
    draw_round_rect(
        mem_dc,
        RECT { left: pad, top: y, right: w - pad, bottom: y + proc_h },
        10,
        pal.card,
        Some(pal.border),
    );
    draw_text(
        mem_dc,
        "TOP PROCESOS (RAM)",
        RECT { left: pad + 12, top: y + 6, right: w - pad - 12, bottom: y + 22 },
        pal.muted,
        state.font_sec,
        DT_LEFT | DT_SINGLELINE,
    );
    for (i, p) in state.top_procs.iter().enumerate() {
        let py = y + 24 + (i as i32) * 18;
        draw_text(
            mem_dc,
            &p.name,
            RECT { left: pad + 12, top: py, right: w - pad - 80, bottom: py + 17 },
            pal.text,
            state.font_body,
            DT_LEFT | DT_SINGLELINE,
        );
        draw_text(
            mem_dc,
            &format!("{} MB", p.ram_mb),
            RECT { left: w - pad - 85, top: py, right: w - pad - 12, bottom: py + 17 },
            pal.muted,
            state.font_body,
            DT_RIGHT | DT_SINGLELINE,
        );
    }

    // Botones inferiores
    let fy = h - 42;
    let bw = (cw - 18) / 4;
    let btns = [
        ("Taskmgr", DashAction::Taskmgr),
        ("Resmon", DashAction::Resmon),
        ("Copiar", DashAction::Copy),
        ("Ajustes", DashAction::Settings),
    ];
    for (i, (lbl, act)) in btns.iter().enumerate() {
        let bx = pad + (i as i32) * (bw + 6);
        let r = RECT {
            left: bx,
            top: fy,
            right: bx + bw,
            bottom: fy + 28,
        };
        let hovered = state.hover_idx == Some(state.hits.len());
        let fill = if hovered { pal.card_hover } else { pal.card };
        draw_round_rect(mem_dc, r, 8, fill, Some(pal.border));
        draw_text(
            mem_dc,
            lbl,
            r,
            pal.text,
            state.font_body,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        state.hits.push(DashHit { rect: r, action: *act });
    }

    unsafe {
        BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bmp);
        DeleteObject(mem_bmp);
        DeleteDC(mem_dc);
        EndPaint(hwnd, &ps);
    }
}
