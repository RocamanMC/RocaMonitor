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
fn color_for(val: u8) -> u32 {
    if val >= 85 {
        0xFF_EF_44_44 // Rojo
    } else if val >= 60 {
        0xFF_F5_9E_0B // Ámbar
    } else {
        0xFF_22_C5_5E // Verde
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

pub fn create_single_metric_icon(val: u8, style: IconStyle, kind: MetricKind) -> HICON {
    let mut c = Canvas16::new();
    let clamped = val.min(99);
    let d0 = (clamped / 10) as usize;
    let d1 = (clamped % 10) as usize;
    let col = color_for(val);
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

pub fn create_combined_icon(cpu: u8, ram: u8) -> HICON {
    let mut c = Canvas16::new();
    let c_col = color_for(cpu);
    let r_col = color_for(ram);

    // Dos barras verticales limpias (izq: CPU, der: RAM) de 5x14 px
    let track = 0x38_FF_FF_FF;
    let bar_h: usize = 14;

    // Fondo de ambas barras
    c.fill_rect(2, 1, 5, bar_h, track);
    c.fill_rect(9, 1, 5, bar_h, track);

    // Relleno desde abajo hacia arriba
    let cpu_fill = ((cpu.min(100) as usize * bar_h) / 100).max(1);
    let ram_fill = ((ram.min(100) as usize * bar_h) / 100).max(1);

    c.fill_rect(2, 1 + bar_h - cpu_fill, 5, cpu_fill, c_col);
    c.fill_rect(9, 1 + bar_h - ram_fill, 5, ram_fill, r_col);

    c.into_hicon()
}
