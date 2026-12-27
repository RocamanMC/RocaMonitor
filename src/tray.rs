use std::mem::size_of;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, HICON, MF_CHECKED,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, PostMessageW, SW_SHOWNORMAL, SetForegroundWindow,
    SetMenuDefaultItem, TPM_BOTTOMALIGN, TPM_LEFTBUTTON, TPM_RIGHTALIGN, TrackPopupMenu, WM_APP,
    WM_NULL,
};

use crate::config::AppConfig;
use crate::icon::{IconStyle, MetricKind, create_combined_icon, create_single_metric_icon};
use crate::metrics::{GpuStats, SystemMetrics, TopConsumers};

const CF_UNICODETEXT: u32 = 13;

pub const WM_TRAY_ICON: u32 = WM_APP + 1;
pub const WM_SHOW_SETTINGS: u32 = WM_APP + 2;
pub const WM_CONFIG_CHANGED: u32 = WM_APP + 3;
pub const WM_SHOW_DASHBOARD: u32 = WM_APP + 4;
pub const WM_SETTINGS_CLOSED: u32 = WM_APP + 5;
pub const WM_DASHBOARD_CLOSED: u32 = WM_APP + 6;

pub const IDM_TASKMGR: usize = 1001;
pub const IDM_DASHBOARD: usize = 1002;
pub const IDM_SETTINGS: usize = 1003;
pub const IDM_TOGGLE_MODE: usize = 1004;
pub const IDM_TOGGLE_STYLE: usize = 1005;
pub const IDM_AUTOSTART: usize = 1006;
pub const IDM_RESMON: usize = 1007;
pub const IDM_COPY_SUMMARY: usize = 1008;
pub const IDM_EXIT: usize = 1009;

const ICON_ID_PRIMARY: u32 = 1;
const ICON_ID_SECONDARY: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayMode {
    TwoIcons,
    OneCombined,
}

struct TraySlot {
    id: u32,
    icon: HICON,
    added: bool,
}

impl TraySlot {
    fn new(id: u32) -> Self {
        Self {
            id,
            icon: null_mut(),
            added: false,
        }
    }

    fn set(&mut self, hwnd: HWND, new_hicon: HICON, tip: &str) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: self.id,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: new_hicon,
            szTip: [0; 128],
            dwState: 0,
            dwStateMask: 0,
            szInfo: [0; 256],
            Anonymous: unsafe { std::mem::zeroed() },
            szInfoTitle: [0; 64],
            dwInfoFlags: 0,
            guidItem: unsafe { std::mem::zeroed() },
            hBalloonIcon: null_mut(),
        };

        let wide_tip: Vec<u16> = tip.encode_utf16().take(127).collect();
        nid.szTip[..wide_tip.len()].copy_from_slice(&wide_tip);

        let cmd = if self.added { NIM_MODIFY } else { NIM_ADD };
        unsafe {
            Shell_NotifyIconW(cmd, &nid);
            if !self.icon.is_null() {
                DestroyIcon(self.icon);
            }
        }
        self.icon = new_hicon;
        self.added = true;
    }

    fn remove(&mut self, hwnd: HWND) {
        if self.added {
            let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = self.id;
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &nid);
                if !self.icon.is_null() {
                    DestroyIcon(self.icon);
                    self.icon = null_mut();
                }
            }
            self.added = false;
        }
    }
}

pub struct TrayManager {
    hwnd: HWND,
    primary: TraySlot,
    secondary: TraySlot,
}

impl TrayManager {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            primary: TraySlot::new(ICON_ID_PRIMARY),
            secondary: TraySlot::new(ICON_ID_SECONDARY),
        }
    }

    pub fn update(
        &mut self,
        m: SystemMetrics,
        cfg: &AppConfig,
        top: Option<&TopConsumers>,
        gpu: Option<GpuStats>,
    ) {
        let net_line = if cfg.show_net {
            format!(
                "\nRed: ↓ {} ↑ {}",
                format_rate(m.net_down_kbps),
                format_rate(m.net_up_kbps)
            )
        } else {
            String::new()
        };

        let top_cpu_str = if m.cpu_percent >= 60 {
            top.and_then(|t| t.top_cpu.as_ref())
                .map(|p| format!(" -> {} ({}%)", short_name(&p.name, 14), p.cpu_percent))
                .unwrap_or_default()
        } else {
            String::new()
        };

        let top_ram_str = if m.ram_percent >= 60 {
            top.and_then(|t| t.top_ram.as_ref())
                .map(|p| format!(" -> {} ({})", short_name(&p.name, 14), format_mb(p.ram_mb)))
                .unwrap_or_default()
        } else {
            String::new()
        };

        match cfg.mode {
            TrayMode::TwoIcons => {
                let tip_cpu = format!(
                    "CPU: {}%{}\nRAM: {}% ({:.1}/{:.1}G){}{}",
                    m.cpu_percent,
                    top_cpu_str,
                    m.ram_percent,
                    m.ram_used_gb,
                    m.ram_total_gb,
                    top_ram_str,
                    net_line
                );
                let tip_ram = format!(
                    "RAM: {}% ({:.1}/{:.1}G){}\nCPU: {}%{}{}",
                    m.ram_percent,
                    m.ram_used_gb,
                    m.ram_total_gb,
                    top_ram_str,
                    m.cpu_percent,
                    top_cpu_str,
                    net_line
                );

                let h_cpu = create_single_metric_icon(
                    m.cpu_percent,
                    cfg.style,
                    MetricKind::Cpu,
                    cfg.alert_threshold,
                );
                let h_ram = create_single_metric_icon(
                    m.ram_percent,
                    cfg.style,
                    MetricKind::Ram,
                    cfg.alert_threshold,
                );
                self.primary.set(self.hwnd, h_cpu, &tip_cpu);
                self.secondary.set(self.hwnd, h_ram, &tip_ram);
            }
            TrayMode::OneCombined => {
                self.secondary.remove(self.hwnd);
                let gpu_line = if cfg.combined_gpu.uses_gpu() {
                    if let Some(g) = gpu {
                        let temp_s = g.temp_c.map(|t| format!(" ({}°C)", t)).unwrap_or_default();
                        let vram_s = if g.vram_total_gb > 0.0 {
                            format!(" · VRAM: {:.1}/{:.1}G", g.vram_used_gb, g.vram_total_gb)
                        } else {
                            String::new()
                        };
                        format!("\nGPU: {}%{}{}", g.util_percent, temp_s, vram_s)
                    } else {
                        String::new()
                    }
                } else {
                    String::new()
                };
                let tip = format!(
                    "CPU: {}%{}\nRAM: {}% ({:.1}/{:.1}G){}{}{}",
                    m.cpu_percent,
                    top_cpu_str,
                    m.ram_percent,
                    m.ram_used_gb,
                    m.ram_total_gb,
                    top_ram_str,
                    gpu_line,
                    net_line
                );
                let gpu_pair = if cfg.combined_gpu.uses_gpu() {
                    gpu.map(|g| {
                        let vram_pct = if g.vram_total_gb > 0.0 {
                            Some(
                                ((g.vram_used_gb / g.vram_total_gb) * 100.0)
                                    .round()
                                    .clamp(0.0, 100.0) as u8,
                            )
                        } else {
                            None
                        };
                        (g.util_percent, vram_pct)
                    })
                } else {
                    None
                };
                let h_comb = create_combined_icon(
                    m.cpu_percent,
                    m.ram_percent,
                    gpu_pair,
                    cfg.combined_gpu,
                    cfg.alert_threshold,
                );
                self.primary.set(self.hwnd, h_comb, &tip);
            }
        }
    }

    pub fn show_balloon_alert(&self, title: &str, body: &str) {
        if !self.primary.added {
            return;
        }
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = ICON_ID_PRIMARY;
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = NIIF_WARNING;

        let wt: Vec<u16> = title.encode_utf16().take(63).collect();
        nid.szInfoTitle[..wt.len()].copy_from_slice(&wt);

        let wb: Vec<u16> = body.encode_utf16().take(255).collect();
        nid.szInfo[..wb.len()].copy_from_slice(&wb);

        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn re_add_after_explorer_restart(
        &mut self,
        m: SystemMetrics,
        cfg: &AppConfig,
        top: Option<&TopConsumers>,
        gpu: Option<GpuStats>,
    ) {
        self.primary.added = false;
        self.secondary.added = false;
        self.update(m, cfg, top, gpu);
    }

    pub fn show_context_menu(&self, cfg: &AppConfig) {
        unsafe {
            let hmenu = CreatePopupMenu();
            if hmenu.is_null() {
                return;
            }

            let lbl_dash = to_wide("Panel rápido (Dashboard)");
            AppendMenuW(hmenu, MF_STRING, IDM_DASHBOARD, lbl_dash.as_ptr());

            let lbl_taskmgr = to_wide("Abrir Administrador de tareas");
            AppendMenuW(hmenu, MF_STRING, IDM_TASKMGR, lbl_taskmgr.as_ptr());
            SetMenuDefaultItem(hmenu, IDM_TASKMGR as u32, 0);

            let lbl_resmon = to_wide("Monitor de recursos (resmon)");
            AppendMenuW(hmenu, MF_STRING, IDM_RESMON, lbl_resmon.as_ptr());

            let lbl_copy = to_wide("Copiar resumen al portapapeles");
            AppendMenuW(hmenu, MF_STRING, IDM_COPY_SUMMARY, lbl_copy.as_ptr());

            AppendMenuW(hmenu, MF_SEPARATOR, 0, null());

            let lbl_settings = to_wide("Configuración y Temas...");
            AppendMenuW(hmenu, MF_STRING, IDM_SETTINGS, lbl_settings.as_ptr());

            let lbl_mode = match cfg.mode {
                TrayMode::TwoIcons => to_wide("Cambiar a 1 icono combinado (Barras)"),
                TrayMode::OneCombined => to_wide("Cambiar a 2 iconos (CPU + RAM)"),
            };
            AppendMenuW(hmenu, MF_STRING, IDM_TOGGLE_MODE, lbl_mode.as_ptr());

            let style_flags = if cfg.style == IconStyle::Pixel {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            let lbl_style = to_wide("Estilo Pixel / Minecraft");
            AppendMenuW(hmenu, style_flags, IDM_TOGGLE_STYLE, lbl_style.as_ptr());

            let auto_flags = if is_autostart_enabled() {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            let lbl_auto = to_wide("Iniciar con Windows");
            AppendMenuW(hmenu, auto_flags, IDM_AUTOSTART, lbl_auto.as_ptr());

            AppendMenuW(hmenu, MF_SEPARATOR, 0, null());

            let lbl_exit = to_wide("Salir");
            AppendMenuW(hmenu, MF_STRING, IDM_EXIT, lbl_exit.as_ptr());

            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            SetForegroundWindow(self.hwnd);
            TrackPopupMenu(
                hmenu,
                TPM_RIGHTALIGN | TPM_BOTTOMALIGN | TPM_LEFTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                null(),
            );
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            DestroyMenu(hmenu);
        }
    }

    pub fn cleanup(&mut self) {
        self.secondary.remove(self.hwnd);
        self.primary.remove(self.hwnd);
    }
}

impl Drop for TrayManager {
    fn drop(&mut self) {
        self.cleanup();
    }
}

fn short_name(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn format_mb(mb: u64) -> String {
    if mb >= 1024 {
        format!("{:.1}G", mb as f32 / 1024.0)
    } else {
        format!("{}M", mb)
    }
}

pub fn format_rate(kbps: f32) -> String {
    if kbps >= 1024.0 {
        format!("{:.1} MB/s", kbps / 1024.0)
    } else {
        format!("{:.0} KB/s", kbps)
    }
}

pub fn open_task_manager() {
    shell_open("taskmgr.exe");
}

pub fn open_resource_monitor() {
    shell_open("resmon.exe");
}

fn shell_open(exe: &str) {
    let op = to_wide("open");
    let file = to_wide(exe);
    unsafe {
        ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn copy_summary_to_clipboard(hwnd: HWND, m: SystemMetrics) {
    let text = format!(
        "RocaMonitor — CPU: {}% | RAM: {}% ({:.1}/{:.1} GB) | Red: ↓ {} ↑ {}",
        m.cpu_percent,
        m.ram_percent,
        m.ram_used_gb,
        m.ram_total_gb,
        format_rate(m.net_down_kbps),
        format_rate(m.net_up_kbps)
    );
    let wide = to_wide(&text);
    let bytes = wide.len() * 2;

    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return;
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if !hmem.is_null() {
            let ptr = GlobalLock(hmem) as *mut u16;
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                GlobalUnlock(hmem);
                SetClipboardData(CF_UNICODETEXT, hmem);
            }
        }
        CloseClipboard();
    }
}

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APP_VALUE_NAME: &str = "RocaMonitor";

pub fn is_autostart_enabled() -> bool {
    let subkey = to_wide(RUN_SUBKEY);
    let val_name = to_wide(APP_VALUE_NAME);
    let mut hkey = null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let res = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        );
        RegCloseKey(hkey);
        res == 0
    }
}

pub fn set_autostart(enable: bool) {
    let subkey = to_wide(RUN_SUBKEY);
    let val_name = to_wide(APP_VALUE_NAME);

    let mut hkey = null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey) != 0 {
            return;
        }

        if !enable {
            RegDeleteValueW(hkey, val_name.as_ptr());
        } else {
            let mut path_buf = [0u16; 512];
            let len = GetModuleFileNameW(null_mut(), path_buf.as_mut_ptr(), path_buf.len() as u32);
            if len > 0 && (len as usize) < path_buf.len() {
                let exe = String::from_utf16_lossy(&path_buf[..len as usize]);
                let quoted = to_wide(&format!("\"{}\"", exe));
                RegSetValueExW(
                    hkey,
                    val_name.as_ptr(),
                    0,
                    REG_SZ,
                    quoted.as_ptr() as *const u8,
                    (quoted.len() * 2) as u32,
                );
            }
        }
        RegCloseKey(hkey);
    }
}

pub fn install_to_local_appdata() -> Option<std::path::PathBuf> {
    let local_app = std::env::var_os("LOCALAPPDATA")?;
    let exe_src = std::env::current_exe().ok()?;
    let dest_dir = std::path::PathBuf::from(local_app).join("RocaMonitor");
    std::fs::create_dir_all(&dest_dir).ok()?;
    let dest_exe = dest_dir.join("roca-monitor.exe");
    if exe_src != dest_exe {
        std::fs::copy(&exe_src, &dest_exe).ok()?;
    }
    Some(dest_exe)
}

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
