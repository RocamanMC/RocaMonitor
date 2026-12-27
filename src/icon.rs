use std::ffi::c_void;
use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

const GRID: usize = 16;
const SCALE: usize = 2; // 32x32 para nitidez en pantallas HiDPI
const SIZE: usize = GRID * SCALE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconStyle {
    Pixel,
    Bar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CombinedGpuMode {
    CpuRamOnly,
    GpuOnLoad,
    TwoVOneH,
    ThreeVertical,
    ThreeHorizontal,
}

impl CombinedGpuMode {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::GpuOnLoad,
            2 => Self::TwoVOneH,
            3 => Self::ThreeVertical,
            4 => Self::ThreeHorizontal,
            _ => Self::CpuRamOnly,
        }
    }

    pub fn to_u32(self) -> u32 {
        match self {
            Self::CpuRamOnly => 0,
            Self::GpuOnLoad => 1,
            Self::TwoVOneH => 2,
            Self::ThreeVertical => 3,
            Self::ThreeHorizontal => 4,
        }
    }

    pub fn uses_gpu(self) -> bool {
        !matches!(self, Self::CpuRamOnly)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricKind {
    Cpu,
    Ram,
}

// Fuente grande y gruesa 6x10 para iconos individuales (CPU / RAM separados)
const FONT_6X10: [[u8; 10]; 10] = [
    [
        0b011110, 0b111111, 0b110011, 0b110011, 0b110011,
        0b110011, 0b110011, 0b110011, 0b111111, 0b011110,
    ], // 0
    [
        0b001100, 0b011100, 0b111100, 0b001100, 0b001100,
        0b001100, 0b001100, 0b001100, 0b111111, 0b111111,
    ], // 1
    [
        0b011110, 0b111111, 0b110011, 0b000011, 0b000110,
        0b001100, 0b011000, 0b110000, 0b111111, 0b111111,
    ], // 2
    [
        0b011110, 0b111111, 0b000011, 0b000011, 0b011110,
        0b011110, 0b000011, 0b000011, 0b111111, 0b011110,
    ], // 3
    [
        0b110011, 0b110011, 0b110011, 0b110011, 0b111111,
        0b111111, 0b000011, 0b000011, 0b000011, 0b000011,
    ], // 4
    [
        0b111111, 0b111111, 0b110000, 0b110000, 0b111110,
        0b111111, 0b000011, 0b000011, 0b111111, 0b011110,
    ], // 5
    [
        0b011110, 0b111111, 0b110000, 0b110000, 0b111110,
        0b111111, 0b110011, 0b110011, 0b111111, 0b011110,
    ], // 6
    [
        0b111111, 0b111111, 0b000011, 0b000110, 0b000110,
        0b001100, 0b001100, 0b001100, 0b001100, 0b001100,
    ], // 7
    [
        0b011110, 0b111111, 0b110011, 0b110011, 0b011110,
        0b011110, 0b110011, 0b110011, 0b111111, 0b011110,
    ], // 8
    [
        0b011110, 0b111111, 0b110011, 0b110011, 0b111111,
        0b011111, 0b000011, 0b000011, 0b111111, 0b011110,
    ], // 9
];

#[inline]
fn color_for(val: u8, red_th: u8) -> u32 {
    let red = red_th.clamp(50, 99);
    let amber = red.saturating_sub(20).max(40);
    if val >= red {
        0xFF_EF_44_44 // Rojo
    } else if val >= amber {
        0xFF_F5_9E_0B // Ámbar
    } else {
        0xFF_22_C5_5E // Verde
    }
}

#[inline]
fn color_for_gpu(val: u8, red_th: u8) -> u32 {
    let red = red_th.clamp(50, 99);
    let amber = red.saturating_sub(20).max(40);
    if val >= red {
        0xFF_EF_44_44 // Rojo
    } else if val >= amber {
        0xFF_F5_9E_0B // Ámbar
    } else {
        0xFF_38_BD_F8 // Cian para distinguir GPU
    }
}

struct Canvas16 {
    grid: [u32; GRID * GRID],
}

impl Canvas16 {
    fn new() -> Self {
        Self {
            grid: [0; GRID * GRID],
        }
    }

    #[inline]
    fn set(&mut self, x: usize, y: usize, argb: u32) {
        if x < GRID && y < GRID {
            self.grid[y * GRID + x] = argb;
        }
    }

    fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, argb: u32) {
        for dy in 0..h {
            for dx in 0..w {
                self.set(x + dx, y + dy, argb);
            }
        }
    }

    fn draw_vbar(&mut self, x: usize, y: usize, w: usize, h: usize, pct: u8, col: u32) {
        self.fill_rect(x, y, w, h, 0x38_FF_FF_FF);
        let fill = if pct == 0 {
            0
        } else {
            ((pct.min(100) as usize * h) / 100).max(1)
        };
        if fill > 0 {
            self.fill_rect(x, y + h - fill, w, fill, col);
        }
    }

    fn draw_hbar(&mut self, x: usize, y: usize, w: usize, h: usize, pct: u8, col: u32) {
        self.fill_rect(x, y, w, h, 0x38_FF_FF_FF);
        let fill = if pct == 0 {
            0
        } else {
            ((pct.min(100) as usize * w) / 100).max(1)
        };
        if fill > 0 {
            self.fill_rect(x, y, fill, h, col);
        }
    }

    /// Barra vertical superpuesta: Cian (GPU), Rosa/Magenta (VRAM) y Morado donde coinciden.
    /// Si alguna supera el umbral, cambia a Ámbar/Rojo de alerta real.
    fn draw_vbar_dual(
        &mut self,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        gpu: u8,
        vram: u8,
        red_th: u8,
    ) {
        self.fill_rect(x, y, w, h, 0x38_FF_FF_FF);
        let g_h = if gpu == 0 { 0 } else { ((gpu.min(100) as usize * h) / 100).max(1) };
        let v_h = if vram == 0 { 0 } else { ((vram.min(100) as usize * h) / 100).max(1) };
        let both = g_h.min(v_h);

        let red = red_th.clamp(50, 99);
        let amber = red.saturating_sub(20).max(40);

        let col_gpu = if gpu >= red {
            0xFF_EF_44_44
        } else if gpu >= amber {
            0xFF_F5_9E_0B
        } else {
            0xFF_38_BD_F8 // Cian (GPU)
        };
        let col_vram = if vram >= red {
            0xFF_EF_44_44
        } else if vram >= amber {
            0xFF_F5_9E_0B
        } else {
            0xFF_F4_72_B6 // Rosa/Magenta (VRAM)
        };
        let col_both = if gpu >= red && vram >= red {
            0xFF_EF_44_44
        } else if gpu >= amber && vram >= amber {
            0xFF_F5_9E_0B
        } else {
            0xFF_A8_55_F7 // Morado (GPU + VRAM)
        };

        if g_h > both {
            self.fill_rect(x, y + h - g_h, w, g_h - both, col_gpu);
        }
        if v_h > both {
            self.fill_rect(x, y + h - v_h, w, v_h - both, col_vram);
        }
        if both > 0 {
            self.fill_rect(x, y + h - both, w, both, col_both);
        }
    }

    /// Barra horizontal superpuesta: Cian (GPU), Rosa/Magenta (VRAM) y Morado donde coinciden.
    fn draw_hbar_dual(
        &mut self,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        gpu: u8,
        vram: u8,
        red_th: u8,
    ) {
        self.fill_rect(x, y, w, h, 0x38_FF_FF_FF);
        let g_w = if gpu == 0 { 0 } else { ((gpu.min(100) as usize * w) / 100).max(1) };
        let v_w = if vram == 0 { 0 } else { ((vram.min(100) as usize * w) / 100).max(1) };
        let both = g_w.min(v_w);

        let red = red_th.clamp(50, 99);
        let amber = red.saturating_sub(20).max(40);

        let col_gpu = if gpu >= red {
            0xFF_EF_44_44
        } else if gpu >= amber {
            0xFF_F5_9E_0B
        } else {
            0xFF_38_BD_F8 // Cian (GPU)
        };
        let col_vram = if vram >= red {
            0xFF_EF_44_44
        } else if vram >= amber {
            0xFF_F5_9E_0B
        } else {
            0xFF_F4_72_B6 // Rosa/Magenta (VRAM)
        };
        let col_both = if gpu >= red && vram >= red {
            0xFF_EF_44_44
        } else if gpu >= amber && vram >= amber {
            0xFF_F5_9E_0B
        } else {
            0xFF_A8_55_F7 // Morado (GPU + VRAM)
        };

        if g_w > both {
            self.fill_rect(x + both, y, g_w - both, h, col_gpu);
        }
        if v_w > both {
            self.fill_rect(x + both, y, v_w - both, h, col_vram);
        }
        if both > 0 {
            self.fill_rect(x, y, both, h, col_both);
        }
    }

    fn draw_glyph_6x10(&mut self, digit: usize, x: usize, y: usize, argb: u32) {
        let glyph = FONT_6X10[digit.min(9)];
        for (ry, row) in glyph.iter().enumerate() {
            for rx in 0..6 {
                if (row >> (5 - rx)) & 1 != 0 {
                    self.set(x + rx, y + ry, argb);
                }
            }
        }
    }

    fn into_hicon(self) -> HICON {
        let mut pixels = [0u32; SIZE * SIZE];
        for y in 0..GRID {
            for x in 0..GRID {
                let c = self.grid[y * GRID + x];
                for sy in 0..SCALE {
                    for sx in 0..SCALE {
                        pixels[(y * SCALE + sy) * SIZE + (x * SCALE + sx)] = c;
                    }
                }
            }
        }

        let mask = [0u8; (SIZE * SIZE) / 8];
        unsafe {
            let hbm_color = CreateBitmap(
                SIZE as i32,
                SIZE as i32,
                1,
                32,
                pixels.as_ptr() as *const c_void,
            );
            let hbm_mask = CreateBitmap(
                SIZE as i32,
                SIZE as i32,
                1,
                1,
                mask.as_ptr() as *const c_void,
            );

            let info = ICONINFO {
                fIcon: 1,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: hbm_mask,
                hbmColor: hbm_color,
            };
            let hicon = CreateIconIndirect(&info);
            DeleteObject(hbm_color);
            DeleteObject(hbm_mask);
            hicon
        }
    }
}

pub fn create_single_metric_icon(
    val: u8,
    style: IconStyle,
    kind: MetricKind,
    red_th: u8,
) -> HICON {
    let mut c = Canvas16::new();
    let clamped = val.min(99);
    let d0 = (clamped / 10) as usize;
    let d1 = (clamped % 10) as usize;
    let col = color_for(val, red_th);
    let bar_w = ((val as usize * 14) / 100).max(1).min(14);

    // Pequeño indicador superior para distinguir CPU (cian) y RAM (violeta)
    let tag_col = match kind {
        MetricKind::Cpu => 0xFF_38_BD_F8,
        MetricKind::Ram => 0xFF_A8_55_F7,
    };
    c.fill_rect(6, 0, 4, 1, tag_col);

    match style {
        IconStyle::Pixel => {
            // Dígitos grandes 6x10 a color + barra fina inferior
            c.draw_glyph_6x10(d0, 1, 2, col);
            c.draw_glyph_6x10(d1, 9, 2, col);

            c.fill_rect(1, 14, 14, 2, 0x40_FF_FF_FF);
            c.fill_rect(1, 14, bar_w, 2, col);
        }
        IconStyle::Bar => {
            // Dígitos grandes 6x10 blancos + barra gruesa inferior
            c.draw_glyph_6x10(d0, 1, 2, 0xFF_F8_FA_FC);
            c.draw_glyph_6x10(d1, 9, 2, 0xFF_F8_FA_FC);

            c.fill_rect(1, 13, 14, 3, 0x35_FF_FF_FF);
            c.fill_rect(1, 13, bar_w, 3, col);
        }
    }

    c.into_hicon()
}

pub fn create_combined_icon(
    cpu: u8,
    ram: u8,
    gpu: Option<(u8, Option<u8>)>,
    layout: CombinedGpuMode,
    red_th: u8,
) -> HICON {
    let mut c = Canvas16::new();
    let c_col = color_for(cpu, red_th);
    let r_col = color_for(ram, red_th);
    let (g, vram_opt) = gpu.unwrap_or((0, None));

    match layout {
        CombinedGpuMode::CpuRamOnly => {
            c.draw_vbar(2, 1, 5, 14, cpu, c_col);
            c.draw_vbar(9, 1, 5, 14, ram, r_col);
        }
        CombinedGpuMode::GpuOnLoad => {
            let v_high = vram_opt.map(|v| v >= 60).unwrap_or(false);
            if g >= 60 || v_high {
                c.draw_vbar(2, 1, 5, 10, cpu, c_col);
                c.draw_vbar(9, 1, 5, 10, ram, r_col);
                if let Some(v) = vram_opt {
                    c.draw_hbar_dual(2, 12, 12, 3, g, v, red_th);
                } else {
                    c.draw_hbar(2, 12, 12, 3, g, color_for(g, red_th));
                }
            } else {
                c.draw_vbar(2, 1, 5, 14, cpu, c_col);
                c.draw_vbar(9, 1, 5, 14, ram, r_col);
            }
        }
        CombinedGpuMode::TwoVOneH => {
            c.draw_vbar(2, 1, 5, 10, cpu, c_col);
            c.draw_vbar(9, 1, 5, 10, ram, r_col);
            if let Some(v) = vram_opt {
                c.draw_hbar_dual(2, 12, 12, 3, g, v, red_th);
            } else {
                c.draw_hbar(2, 12, 12, 3, g, color_for_gpu(g, red_th));
            }
        }
        CombinedGpuMode::ThreeVertical => {
            c.draw_vbar(1, 1, 4, 14, cpu, c_col);
            c.draw_vbar(6, 1, 4, 14, ram, r_col);
            if let Some(v) = vram_opt {
                c.draw_vbar_dual(11, 1, 4, 14, g, v, red_th);
            } else {
                c.draw_vbar(11, 1, 4, 14, g, color_for_gpu(g, red_th));
            }
        }
        CombinedGpuMode::ThreeHorizontal => {
            c.draw_hbar(1, 2, 14, 3, cpu, c_col);
            c.draw_hbar(1, 7, 14, 3, ram, r_col);
            if let Some(v) = vram_opt {
                c.draw_hbar_dual(1, 12, 14, 3, g, v, red_th);
            } else {
                c.draw_hbar(1, 12, 14, 3, g, color_for_gpu(g, red_th));
            }
        }
    }

    c.into_hicon()
}
