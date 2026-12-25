//! Dynamic accent theme extracted from the desktop wallpaper using WIC (cached by path + mtime).

use std::fs;
use std::path::Path;
use std::time::SystemTime;

use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeMedianCut,
    WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_core::{HSTRING, w};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub accent: [u8; 3],
    pub contrast: [u8; 3],
    pub card_bg: [u8; 4],
    pub accent_subtle: [u8; 4],
    /// AABBGGRR format for SetWindowCompositionAttribute
    pub acrylic_gradient: u32,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            accent: [0xD7, 0x19, 0x20], // Nothing iconic red
            contrast: [0xFF, 0xFF, 0xFF],
            card_bg: [0x1C, 0x1A, 0x1A, 0xEE],
            accent_subtle: [0xD7, 0x19, 0x20, 0x26],
            acrylic_gradient: 0xB0181616,
        }
    }
}

pub struct ThemeCache {
    last_path: Option<String>,
    last_mtime: Option<SystemTime>,
    cached: Theme,
}

impl Default for ThemeCache {
    fn default() -> Self {
        Self {
            last_path: None,
            last_mtime: None,
            cached: Theme::default(),
        }
    }
}

impl ThemeCache {
    pub fn extract(&mut self) -> Theme {
        let wp_path = read_wallpaper_path();
        if let Some(ref path) = wp_path {
            if Path::new(path).exists() {
                let mtime = fs::metadata(path).and_then(|m| m.modified()).ok();
                if self.last_path.as_deref() == Some(path.as_str()) && self.last_mtime == mtime {
                    return self.cached;
                }
                if let Some(rgb) = sample_wallpaper_wic(path) {
                    let theme = build_theme(rgb);
                    self.last_path = Some(path.clone());
                    self.last_mtime = mtime;
                    self.cached = theme;
                    return theme;
                }
            }
        }

        let fallback_rgb = read_dwm_accent_color().unwrap_or([0xD7, 0x19, 0x20]);
        let theme = build_theme(fallback_rgb);
        self.last_path = wp_path;
        self.last_mtime = None;
        self.cached = theme;
        theme
    }
}

fn relative_luminance(rgb: [u8; 3]) -> f32 {
    let lin = |ch: u8| -> f32 {
        let c = f32::from(ch) / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}

pub fn contrast_ratio(a: [u8; 3], b: [u8; 3]) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn build_theme(raw: [u8; 3]) -> Theme {
    let (h, s, v) = rgb_to_hsv(raw);
    let s_adj = s.clamp(0.38, 0.85);
    let mut v_adj = v.clamp(0.60, 0.90);
    let mut accent = hsv_to_rgb(h, s_adj, v_adj);

    let dark_ink = [0x11, 0x13, 0x15];
    let white_ink = [0xFF, 0xFF, 0xFF];
    let contrast = if contrast_ratio(accent, dark_ink) >= contrast_ratio(accent, white_ink) {
        dark_ink
    } else {
        white_ink
    };

    for _ in 0..12 {
        if contrast_ratio(accent, contrast) >= 4.5 {
            break;
        }
        if contrast == dark_ink {
            v_adj = (v_adj + 0.04).min(0.98);
        } else {
            v_adj = (v_adj - 0.04).max(0.32);
        }
        accent = hsv_to_rgb(h, s_adj, v_adj);
    }

    // Neutral graphite surface with only a whisper of the wallpaper hue
    let dark = hsv_to_rgb(h, 0.09, 0.12);
    let card_bg = [dark[0], dark[1], dark[2], 0xEE];
    let accent_subtle = [accent[0], accent[1], accent[2], 0x26];
    let acrylic_gradient =
        0xB000_0000 | (u32::from(dark[2]) << 16) | (u32::from(dark[1]) << 8) | u32::from(dark[0]);

    Theme {
        accent,
        contrast,
        card_bg,
        accent_subtle,
        acrylic_gradient,
    }
}

fn read_wallpaper_path() -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut byte_len = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Desktop"),
            w!("Wallpaper"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut byte_len),
        )
    };
    if status.is_err() {
        return None;
    }
    let u16_len = (byte_len as usize / 2).min(buf.len());
    let end = buf[..u16_len].iter().position(|&c| c == 0).unwrap_or(u16_len);
    let s = String::from_utf16_lossy(&buf[..end]);
    if s.is_empty() { None } else { Some(s) }
}

fn read_dwm_accent_color() -> Option<[u8; 3]> {
    let mut val: u32 = 0;
    let mut byte_len = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\DWM"),
            w!("AccentColor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut val as *mut u32).cast()),
            Some(&mut byte_len),
        )
    };
    if status.is_err() {
        return None;
    }
    let r = (val & 0xFF) as u8;
    let g = ((val >> 8) & 0xFF) as u8;
    let b = ((val >> 16) & 0xFF) as u8;
    if r == 0 && g == 0 && b == 0 {
        None
    } else {
        Some([r, g, b])
    }
}

/// Decodes and scales the wallpaper down to 48x48 via WIC (9 KB pixel buffer).
fn sample_wallpaper_wic(path: &str) -> Option<[u8; 3]> {
    const DIM: u32 = 48;
    const STRIDE: u32 = DIM * 4;
    let mut pixels = [0u8; (STRIDE * DIM) as usize];

    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let hpath = HSTRING::from(path);
        let decoder = factory
            .CreateDecoderFromFilename(
                &hpath,
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;

        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&frame, DIM, DIM, WICBitmapInterpolationModeFant)
            .ok()?;

        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )
            .ok()?;

        converter
            .CopyPixels(std::ptr::null(), STRIDE, &mut pixels)
            .ok()?;
    }

    let mut best: Option<[u8; 3]> = None;
    let mut best_score = -1.0f32;
    for px in pixels.chunks_exact(4) {
        let rgb = [px[2], px[1], px[0]]; // BGRA -> RGB
        let (_, s, v) = rgb_to_hsv(rgb);
        if v > 0.15 && v < 0.95 && s > 0.15 {
            let score = s * (1.0 - (v - 0.65).abs());
            if score > best_score {
                best_score = score;
                best = Some(rgb);
            }
        }
    }
    best
}

pub fn rgb_to_hsv(rgb: [u8; 3]) -> (f32, f32, f32) {
    let r = f32::from(rgb[0]) / 255.0;
    let g = f32::from(rgb[1]) / 255.0;
    let b = f32::from(rgb[2]) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let mut h = 0.0f32;
    if delta > 0.0001 {
        if (max - r).abs() < f32::EPSILON {
            h = (g - b) / delta + if g < b { 6.0 } else { 0.0 };
        } else if (max - g).abs() < f32::EPSILON {
            h = (b - r) / delta + 2.0;
        } else {
            h = (r - g) / delta + 4.0;
        }
        h /= 6.0;
    }

    let s = if max <= 0.0 { 0.0 } else { delta / max };
    (h, s, max)
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    if s <= 0.0 {
        let val = (v * 255.0).clamp(0.0, 255.0) as u8;
        return [val, val, val];
    }
    let hh = (h - h.floor()) * 6.0;
    let i = hh.floor() as i32;
    let f = hh - hh.floor();
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));

    let (r, g, b) = match i {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };

    [
        (r * 255.0).clamp(0.0, 255.0) as u8,
        (g * 255.0).clamp(0.0, 255.0) as u8,
        (b * 255.0).clamp(0.0, 255.0) as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_roundtrip_preserves_color() {
        let red = [0xD7, 0x19, 0x20];
        let (h, s, v) = rgb_to_hsv(red);
        let back = hsv_to_rgb(h, s, v);
        assert!((i16::from(back[0]) - i16::from(red[0])).abs() <= 2);
        assert!((i16::from(back[1]) - i16::from(red[1])).abs() <= 2);
        assert!((i16::from(back[2]) - i16::from(red[2])).abs() <= 2);
    }

    #[test]
    fn build_theme_has_valid_alpha_and_acrylic() {
        let t = build_theme([0x20, 0x80, 0xFF]);
        assert_eq!(t.card_bg[3], 0xEE);
        assert_eq!(t.accent_subtle[3], 0x26);
        assert_eq!(t.acrylic_gradient >> 24, 0xB0);
    }

    #[test]
    fn build_theme_meets_wcag_aa_contrast() {
        let samples = [
            [0x51, 0xA6, 0x4D], // green
            [0xD7, 0x19, 0x20], // red
            [0xF5, 0xE0, 0x20], // yellow
            [0x20, 0x80, 0xFF], // blue
            [0x8A, 0x3F, 0xFC], // purple
            [0x10, 0xD0, 0xE0], // cyan
            [0x80, 0x80, 0x80], // gray
        ];
        for rgb in samples {
            let t = build_theme(rgb);
            let cr = contrast_ratio(t.accent, t.contrast);
            assert!(
                cr >= 4.5,
                "contrast {cr:.2} < 4.5 for input {rgb:?} -> accent {:?} / contrast {:?}",
                t.accent,
                t.contrast
            );
        }
    }
}
