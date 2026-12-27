use std::mem::size_of;
use std::ptr::null_mut;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_READ, REG_DWORD, RegCloseKey, RegCreateKeyW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};

use crate::icon::{CombinedGpuMode, IconStyle};
use crate::tray::{TrayMode, to_wide};

const CFG_SUBKEY: &str = "Software\\RocaMonitor";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppTheme {
    SlateDark,
    MidnightPurple,
    EmeraldDark,
    CleanLight,
}

impl AppTheme {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::MidnightPurple,
            2 => Self::EmeraldDark,
            3 => Self::CleanLight,
            _ => Self::SlateDark,
        }
    }

    pub fn to_u32(self) -> u32 {
        match self {
            Self::SlateDark => 0,
            Self::MidnightPurple => 1,
            Self::EmeraldDark => 2,
            Self::CleanLight => 3,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::SlateDark => "Oscuro Slate",
            Self::MidnightPurple => "Noche Púrpura",
            Self::EmeraldDark => "Esmeralda",
            Self::CleanLight => "Claro",
        }
    }

    pub fn is_dark(self) -> bool {
        !matches!(self, Self::CleanLight)
    }

    pub fn palette(self) -> ThemePalette {
        // COLORREF en Win32 GDI es 0x00BBGGRR
        match self {
            Self::SlateDark => ThemePalette {
                bg: 0x00_2A_17_0F,       // #0F172A
                card: 0x00_3B_29_1E,     // #1E293B
                card_hover: 0x00_4B_37_27,
                border: 0x00_55_41_33,   // #334155
                text: 0x00_FC_FA_F8,     // #F8FAFC
                muted: 0x00_B8_A3_94,    // #94A3B8
                accent: 0x00_F8_BD_38,   // #38BDF8 (Cian)
                accent_text: 0x00_2A_17_0F,
                cpu_col: 0x00_F8_BD_38,  // #38BDF8
                ram_col: 0x00_F7_55_A8,  // #A855F7
                gpu_col: 0x00_5E_C5_22,  // #22C55E
            },
            Self::MidnightPurple => ThemePalette {
                bg: 0x00_1C_11_13,       // #13111C
                card: 0x00_2E_1B_1F,     // #1F1B2E
                card_hover: 0x00_3D_26_2C,
                border: 0x00_52_35_3E,
                text: 0x00_FA_F5_F5,
                muted: 0x00_B8_A0_AD,
                accent: 0x00_F7_55_A8,   // #A855F7 (Púrpura)
                accent_text: 0x00_FF_FF_FF,
                cpu_col: 0x00_F8_BD_38,
                ram_col: 0x00_F7_55_A8,
                gpu_col: 0x00_B6_72_F4,
            },
            Self::EmeraldDark => ThemePalette {
                bg: 0x00_12_14_07,       // #071412
                card: 0x00_20_24_0F,     // #0F2420
                card_hover: 0x00_2B_32_16,
                border: 0x00_3E_4A_22,
                text: 0x00_F4_FA_F6,
                muted: 0x00_A2_B5_9A,
                accent: 0x00_5E_C5_22,   // #22C55E (Esmeralda)
                accent_text: 0x00_12_14_07,
                cpu_col: 0x00_5E_C5_22,
                ram_col: 0x00_D4_B6_06,
                gpu_col: 0x00_F8_BD_38,
            },
            Self::CleanLight => ThemePalette {
                bg: 0x00_F6_F2_EE,       // #EEF2F6
                card: 0x00_FF_FF_FF,     // #FFFFFF
                card_hover: 0x00_F1_E8_E2,
                border: 0x00_E1_D5_CB,   // #CBD5E1
                text: 0x00_2A_17_0F,     // #0F172A
                muted: 0x00_8B_74_64,    // #64748B
                accent: 0x00_EB_63_25,   // #2563EB (Azul)
                accent_text: 0x00_FF_FF_FF,
                cpu_col: 0x00_EB_63_25,
                ram_col: 0x00_EA_33_93,
                gpu_col: 0x00_4A_A3_16,
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub bg: u32,
    pub card: u32,
    pub card_hover: u32,
    pub border: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub accent_text: u32,
    pub cpu_col: u32,
    pub ram_col: u32,
    pub gpu_col: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppConfig {
    pub mode: TrayMode,
    pub combined_gpu: CombinedGpuMode,
    pub style: IconStyle,
    pub interval_ms: u32,
    pub show_net: bool,
    pub alerts_enabled: bool,
    pub alert_threshold: u8,
    pub theme: AppTheme,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            mode: TrayMode::TwoIcons,
            combined_gpu: CombinedGpuMode::CpuRamOnly,
            style: IconStyle::Pixel,
            interval_ms: 1500,
            show_net: true,
            alerts_enabled: true,
            alert_threshold: 90,
            theme: AppTheme::SlateDark,
        }
    }
}

impl AppConfig {
    pub fn load() -> Self {
        let mut cfg = Self::default();
        let subkey = to_wide(CFG_SUBKEY);
        let mut hkey = null_mut();

        unsafe {
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
                return cfg;
            }

            if let Some(v) = read_dword(hkey, "Mode") {
                cfg.mode = if v == 1 {
                    TrayMode::OneCombined
                } else {
                    TrayMode::TwoIcons
                };
            }
            if let Some(v) = read_dword(hkey, "CombinedGpu") {
                cfg.combined_gpu = CombinedGpuMode::from_u32(v);
            }
            if let Some(v) = read_dword(hkey, "Style") {
                cfg.style = if v == 1 {
                    IconStyle::Bar
                } else {
                    IconStyle::Pixel
                };
            }
            if let Some(v) = read_dword(hkey, "IntervalMs") {
                if matches!(v, 1000 | 1500 | 3000) {
                    cfg.interval_ms = v;
                }
            }
            if let Some(v) = read_dword(hkey, "ShowNet") {
                cfg.show_net = v != 0;
            }
            if let Some(v) = read_dword(hkey, "Alerts") {
                cfg.alerts_enabled = v != 0;
            }
            if let Some(v) = read_dword(hkey, "AlertThreshold") {
                if (50..=99).contains(&v) {
                    cfg.alert_threshold = v as u8;
                }
            }
            if let Some(v) = read_dword(hkey, "Theme") {
                cfg.theme = AppTheme::from_u32(v);
            }

            RegCloseKey(hkey);
        }

        cfg
    }

    pub fn save(&self) {
        let subkey = to_wide(CFG_SUBKEY);
        let mut hkey = null_mut();

        unsafe {
            if RegCreateKeyW(HKEY_CURRENT_USER, subkey.as_ptr(), &mut hkey) != 0 {
                return;
            }

            let mode_val: u32 = match self.mode {
                TrayMode::TwoIcons => 0,
                TrayMode::OneCombined => 1,
            };
            let style_val: u32 = match self.style {
                IconStyle::Pixel => 0,
                IconStyle::Bar => 1,
            };

            write_dword(hkey, "Mode", mode_val);
            write_dword(hkey, "CombinedGpu", self.combined_gpu.to_u32());
            write_dword(hkey, "Style", style_val);
            write_dword(hkey, "IntervalMs", self.interval_ms);
            write_dword(hkey, "ShowNet", u32::from(self.show_net));
            write_dword(hkey, "Alerts", u32::from(self.alerts_enabled));
            write_dword(hkey, "AlertThreshold", self.alert_threshold as u32);
            write_dword(hkey, "Theme", self.theme.to_u32());

            RegCloseKey(hkey);
        }
    }
}

unsafe fn read_dword(hkey: *mut core::ffi::c_void, name: &str) -> Option<u32> {
    let wname = to_wide(name);
    let mut val: u32 = 0;
    let mut len: u32 = size_of::<u32>() as u32;
    let mut ty: u32 = 0;
    let res = unsafe {
        RegQueryValueExW(
            hkey,
            wname.as_ptr(),
            null_mut(),
            &mut ty,
            &mut val as *mut u32 as *mut u8,
            &mut len,
        )
    };
    if res == 0 && ty == REG_DWORD {
        Some(val)
    } else {
        None
    }
}

unsafe fn write_dword(hkey: *mut core::ffi::c_void, name: &str, val: u32) {
    let wname = to_wide(name);
    unsafe {
        RegSetValueExW(
            hkey,
            wname.as_ptr(),
            0,
            REG_DWORD,
            &val as *const u32 as *const u8,
            size_of::<u32>() as u32,
        );
    }
}
