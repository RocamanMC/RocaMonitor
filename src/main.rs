#![windows_subsystem = "windows"]

mod config;
mod dashboard_ui;
mod icon;
mod metrics;
mod settings_ui;
mod tray;
mod ui_draw;

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GWLP_USERDATA, GetMessageW,
    GetWindowLongPtrW, KillTimer, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SetTimer, SetWindowLongPtrW, TranslateMessage, WM_COMMAND, WM_DESTROY,
    WM_LBUTTONUP, WM_MBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
};

unsafe extern "system" {
    fn CreateMutexW(
        lp_mutex_attributes: *const c_void,
        b_initial_owner: i32,
        lp_name: *const u16,
    ) -> *mut c_void;
}

use config::AppConfig;
use dashboard_ui::DashboardWindow;
use icon::IconStyle;
use metrics::{
    AlertTracker, GpuSampler, GpuStats, MetricsHistory, MetricsSampler, ProcessSampler,
    SystemMetrics, TopConsumers,
};
use settings_ui::SettingsWindow;
use tray::{
    IDM_AUTOSTART, IDM_COPY_SUMMARY, IDM_DASHBOARD, IDM_EXIT, IDM_RESMON, IDM_SETTINGS,
    IDM_TASKMGR, IDM_TOGGLE_MODE, IDM_TOGGLE_STYLE, TrayManager, TrayMode, WM_CONFIG_CHANGED,
    WM_DASHBOARD_CLOSED, WM_SETTINGS_CLOSED, WM_SHOW_DASHBOARD, WM_SHOW_SETTINGS, WM_TRAY_ICON,
    copy_summary_to_clipboard, is_autostart_enabled, open_resource_monitor, open_task_manager,
    set_autostart, to_wide,
};

const TIMER_ID: usize = 1;

struct AppState {
    cfg: AppConfig,
    sampler: MetricsSampler,
    proc_sampler: ProcessSampler,
    tray_gpu_sampler: Option<GpuSampler>,
    history: MetricsHistory,
    alerts: AlertTracker,
    tray: TrayManager,
    settings: Option<SettingsWindow>,
    dashboard: Option<DashboardWindow>,
    last_metrics: SystemMetrics,
    last_top: TopConsumers,
    last_gpu: Option<GpuStats>,
    wm_taskbar_created: u32,
}

fn sync_tray_gpu_sampler(cfg: &AppConfig, slot: &mut Option<GpuSampler>) {
    let need = cfg.mode == TrayMode::OneCombined && cfg.combined_gpu.uses_gpu();
    if need && slot.is_none() {
        *slot = GpuSampler::new();
    } else if !need && slot.is_some() {
        *slot = None;
    }
}

fn main() {
    unsafe {
        let mutex_name = to_wide("Local\\RocaMonitor_SingleInstance");
        let hmutex = CreateMutexW(null(), 1, mutex_name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let class_name = to_wide("RocaMonitorTrayClass");
            let existing = FindWindowW(class_name.as_ptr(), null());
            if !existing.is_null() {
                PostMessageW(existing, WM_SHOW_SETTINGS, 0, 0);
            }
            if !hmutex.is_null() {
                CloseHandle(hmutex);
            }
            return;
        }

        let hinstance = GetModuleHandleW(null());
        let class_name = to_wide("RocaMonitorTrayClass");

        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
        };

        if RegisterClassW(&wc) == 0 {
            if !hmutex.is_null() {
                CloseHandle(hmutex);
            }
            return;
        }

        let title = to_wide("RocaMonitor");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );

        if hwnd.is_null() {
            if !hmutex.is_null() {
                CloseHandle(hmutex);
            }
            return;
        }

        let wm_taskbar_created = RegisterWindowMessageW(to_wide("TaskbarCreated").as_ptr());
        let cfg = AppConfig::load();
        let mut sampler = MetricsSampler::new();
        let mut proc_sampler = ProcessSampler::new();
        let initial = sampler.sample(cfg.show_net);
        let initial_top = if initial.cpu_percent >= 60 || initial.ram_percent >= 60 {
            proc_sampler.sample_top()
        } else {
            TopConsumers {
                top_cpu: None,
                top_ram: None,
            }
        };
        let mut history = MetricsHistory::new();
        history.push(initial);

        let mut tray_gpu_sampler = None;
        sync_tray_gpu_sampler(&cfg, &mut tray_gpu_sampler);
        let initial_gpu = tray_gpu_sampler.as_ref().and_then(|s| s.sample());

        let mut tray = TrayManager::new(hwnd);
        tray.update(initial, &cfg, Some(&initial_top), initial_gpu);

        let mut state = Box::new(AppState {
            cfg,
            sampler,
            proc_sampler,
            tray_gpu_sampler,
            history,
            alerts: AlertTracker::new(),
            tray,
            settings: None,
            dashboard: None,
            last_metrics: initial,
            last_top: initial_top,
            last_gpu: initial_gpu,
            wm_taskbar_created,
        });

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut AppState) as isize);
        SetTimer(hwnd, TIMER_ID, state.cfg.interval_ms, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        KillTimer(hwnd, TIMER_ID);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        state.tray.cleanup();

        if !hmutex.is_null() {
            CloseHandle(hmutex);
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppState;

    if !ptr.is_null() {
        let state = unsafe { &mut *ptr };

        if msg == state.wm_taskbar_created && state.wm_taskbar_created != 0 {
            state.tray.re_add_after_explorer_restart(
                state.last_metrics,
                &state.cfg,
                Some(&state.last_top),
                state.last_gpu,
            );
            return 0;
        }

        match msg {
            WM_TIMER if wparam == TIMER_ID => {
                let dash_open = state
                    .dashboard
                    .as_ref()
                    .map(|d| d.is_visible())
                    .unwrap_or(false);
                let m = state.sampler.sample(state.cfg.show_net || dash_open);
                if m.cpu_percent >= 60 || m.ram_percent >= 60 {
                    state.last_top = state.proc_sampler.sample_top();
                } else {
                    state.last_top = TopConsumers {
                        top_cpu: None,
                        top_ram: None,
                    };
                }
                state.last_gpu = state.tray_gpu_sampler.as_ref().and_then(|s| s.sample());
                state.last_metrics = m;
                state.history.push(m);
                state
                    .tray
                    .update(m, &state.cfg, Some(&state.last_top), state.last_gpu);

                if let Some(ref mut d) = state.dashboard {
                    d.update_data(&state.cfg, m, &state.history, false);
                }

                if let Some(alert_msg) = state
                    .alerts
                    .check(m, state.cfg.alerts_enabled, state.cfg.alert_threshold)
                {
                    state
                        .tray
                        .show_balloon_alert("RocaMonitor — Carga alta", &alert_msg);
                }
                return 0;
            }
            WM_SHOW_SETTINGS => {
                if state.settings.is_none() {
                    state.settings = SettingsWindow::new(hwnd, state.cfg);
                }
                if let Some(ref mut s) = state.settings {
                    s.show(&state.cfg);
                }
                return 0;
            }
            WM_SHOW_DASHBOARD => {
                if state.dashboard.is_none() {
                    state.dashboard = DashboardWindow::new(hwnd, state.cfg, state.last_metrics);
                }
                if let Some(ref mut d) = state.dashboard {
                    d.show(&state.cfg, state.last_metrics, &state.history);
                }
                return 0;
            }
            WM_SETTINGS_CLOSED => {
                state.settings = None;
                return 0;
            }
            WM_DASHBOARD_CLOSED => {
                state.dashboard = None;
                return 0;
            }
            WM_CONFIG_CHANGED => {
                state.cfg = AppConfig::load();
                sync_tray_gpu_sampler(&state.cfg, &mut state.tray_gpu_sampler);
                unsafe {
                    KillTimer(hwnd, TIMER_ID);
                    SetTimer(hwnd, TIMER_ID, state.cfg.interval_ms, None);
                }
                let dash_open = state
                    .dashboard
                    .as_ref()
                    .map(|d| d.is_visible())
                    .unwrap_or(false);
                let m = state.sampler.sample(state.cfg.show_net || dash_open);
                state.last_gpu = state.tray_gpu_sampler.as_ref().and_then(|s| s.sample());
                state.last_metrics = m;
                state
                    .tray
                    .update(m, &state.cfg, Some(&state.last_top), state.last_gpu);
                if let Some(ref mut d) = state.dashboard {
                    d.update_data(&state.cfg, m, &state.history, false);
                }
                return 0;
            }
            WM_TRAY_ICON => {
                let mouse_msg = (lparam as u32) & 0xFFFF;
                if mouse_msg == WM_LBUTTONUP {
                    open_task_manager();
                } else if mouse_msg == WM_MBUTTONUP {
                    if state.dashboard.is_none() {
                        state.dashboard = DashboardWindow::new(hwnd, state.cfg, state.last_metrics);
                    }
                    if let Some(ref mut d) = state.dashboard {
                        d.show(&state.cfg, state.last_metrics, &state.history);
                    }
                } else if mouse_msg == WM_RBUTTONUP {
                    state.tray.show_context_menu(&state.cfg);
                }
                return 0;
            }
            WM_COMMAND => {
                let cmd = wparam & 0xFFFF;
                match cmd {
                    IDM_DASHBOARD => {
                        if state.dashboard.is_none() {
                            state.dashboard =
                                DashboardWindow::new(hwnd, state.cfg, state.last_metrics);
                        }
                        if let Some(ref mut d) = state.dashboard {
                            d.show(&state.cfg, state.last_metrics, &state.history);
                        }
                    }
                    IDM_TASKMGR => open_task_manager(),
                    IDM_RESMON => open_resource_monitor(),
                    IDM_COPY_SUMMARY => copy_summary_to_clipboard(hwnd, state.last_metrics),
                    IDM_SETTINGS => {
                        if state.settings.is_none() {
                            state.settings = SettingsWindow::new(hwnd, state.cfg);
                        }
                        if let Some(ref mut s) = state.settings {
                            s.show(&state.cfg);
                        }
                    }
                    IDM_TOGGLE_MODE => {
                        state.cfg.mode = match state.cfg.mode {
                            TrayMode::TwoIcons => TrayMode::OneCombined,
                            TrayMode::OneCombined => TrayMode::TwoIcons,
                        };
                        state.cfg.save();
                        sync_tray_gpu_sampler(&state.cfg, &mut state.tray_gpu_sampler);
                        state.last_gpu = state.tray_gpu_sampler.as_ref().and_then(|s| s.sample());
                        state.tray.update(
                            state.last_metrics,
                            &state.cfg,
                            Some(&state.last_top),
                            state.last_gpu,
                        );
                        if let Some(ref mut s) = state.settings {
                            s.sync_from_config(&state.cfg);
                        }
                    }
                    IDM_TOGGLE_STYLE => {
                        state.cfg.style = match state.cfg.style {
                            IconStyle::Pixel => IconStyle::Bar,
                            IconStyle::Bar => IconStyle::Pixel,
                        };
                        state.cfg.save();
                        state.tray.update(
                            state.last_metrics,
                            &state.cfg,
                            Some(&state.last_top),
                            state.last_gpu,
                        );
                        if let Some(ref mut s) = state.settings {
                            s.sync_from_config(&state.cfg);
                        }
                    }
                    IDM_AUTOSTART => {
                        set_autostart(!is_autostart_enabled());
                        if let Some(ref mut s) = state.settings {
                            s.sync_from_config(&state.cfg);
                        }
                    }
                    IDM_EXIT => {
                        state.tray.cleanup();
                        unsafe { PostQuitMessage(0) };
                    }
                    _ => {}
                }
                return 0;
            }
            WM_DESTROY => {
                state.tray.cleanup();
                unsafe { PostQuitMessage(0) };
                return 0;
            }
            _ => {}
        }
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
