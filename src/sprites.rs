//! Handcrafted pixel-art cat sprites (Stardew Valley / Terraria / Webbed style)
//! modeled after the girlfriend's drawing: black fluffy cat with 3 crimson forehead stripes,
//! pale beige inner ears, amber eyes, tiny gray nose & fangs, and red-striped tail on the left.

use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_PROPERTIES, ID2D1Bitmap, ID2D1DCRenderTarget,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    IWICImagingFactory, WICBitmapEncoderNoCache,
};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, STREAM_SEEK_SET};
use windows_numerics::Vector2;

pub struct Sprite {
    pub w: u32,
    pub h: u32,
    /// Premultiplied BGRA pixels for Direct2D / GDI DIB sections.
    pub bgra_premul: Vec<u8>,
    /// Straight BGRA pixels for PNG / ICO encoding via WIC.
    pub bgra_straight: Vec<u8>,
}

impl Sprite {
    /// Nearest-neighbor integer upscale returning straight BGRA bytes (crisp pixel art, zero blur).
    pub fn upscale_bgra_straight(&self, factor: u32) -> (u32, u32, Vec<u8>) {
        let f = factor.max(1);
        let nw = self.w * f;
        let nh = self.h * f;
        let mut out = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            let sy = (y / f) as usize;
            for x in 0..nw {
                let sx = (x / f) as usize;
                let si = (sy * self.w as usize + sx) * 4;
                let di = ((y * nw + x) as usize) * 4;
                out[di..di + 4].copy_from_slice(&self.bgra_straight[si..si + 4]);
            }
        }
        (nw, nh, out)
    }

    /// Nearest-neighbor integer upscale returning premultiplied BGRA bytes (for HICON / DIB).
    pub fn upscale_bgra_premul(&self, factor: u32) -> (u32, u32, Vec<u8>) {
        let f = factor.max(1);
        let nw = self.w * f;
        let nh = self.h * f;
        let mut out = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            let sy = (y / f) as usize;
            for x in 0..nw {
                let sx = (x / f) as usize;
                let si = (sy * self.w as usize + sx) * 4;
                let di = ((y * nw + x) as usize) * 4;
                out[di..di + 4].copy_from_slice(&self.bgra_premul[si..si + 4]);
            }
        }
        (nw, nh, out)
    }
}

fn color_for(ch: u8) -> [u8; 4] {
    // Returns [R, G, B, A]
    match ch {
        b'.' | b' ' => [0x00, 0x00, 0x00, 0x00], // transparent
        // Cat fur & outline
        b'K' => [0x0B, 0x0B, 0x0E, 0xFF], // deep outline black
        b'B' => [0x1B, 0x1B, 0x1F, 0xFF], // base charcoal-black fur
        b'b' => [0x2C, 0x2C, 0x34, 0xFF], // midtone fur
        b'H' => [0x3F, 0x3F, 0x4A, 0xFF], // fur highlight
        b'S' => [0x64, 0x64, 0x70, 0xFF], // subtle rim (for dark taskbars)
        // Red forehead stripes & tail rings
        b'R' => [0xD8, 0x2B, 0x2B, 0xFF], // crimson red
        b'r' => [0xEC, 0x3E, 0x3E, 0xFF], // bright red highlight
        // Inner ears
        b'E' => [0xA8, 0xA4, 0x9A, 0xFF], // pale warm beige-gray
        b'e' => [0xC4, 0xC0, 0xB5, 0xFF], // light inner ear
        // Eyes & face
        b'W' => [0xEE, 0xED, 0xE7, 0xFF], // warm white sclera / sparkle
        b'A' => [0xEA, 0x92, 0x24, 0xFF], // amber iris
        b'a' => [0xF8, 0xB2, 0x3C, 0xFF], // bright amber-gold iris
        b'P' => [0x11, 0x11, 0x14, 0xFF], // pupil
        b'N' => [0x8A, 0x87, 0x80, 0xFF], // tiny warm-gray nose
        b'F' => [0xF2, 0xF2, 0xEE, 0xFF], // tiny white fang
        // Disconnected (sleepy muted gray cat)
        b'G' => [0x6D, 0x6D, 0x76, 0xFF], // muted fur
        b'g' => [0x50, 0x50, 0x58, 0xFF], // darker muted outline/eye
        b'M' => [0x9A, 0x9A, 0xA4, 0xFF], // muted stripe/inner ear
        // Laptop & phone gadget colors
        b'L' => [0xCD, 0xD2, 0xDB, 0xFF], // silver-gray laptop lid
        b'l' => [0x8D, 0x95, 0xA5, 0xFF], // shaded laptop keyboard/edge
        b'D' => [0x3B, 0x41, 0x50, 0xFF], // dark phone body / laptop frame
        b'C' => [0x8C, 0xE0, 0xFF, 0xFF], // glowing cyan screen
        b'c' => [0xE0, 0xF2, 0xFE, 0xFF], // bright screen glare
        // App icon background squircle (warm olive-charcoal inspired by drawing)
        b'Q' => [0x37, 0x35, 0x2F, 0xFF], // squircle fill
        b'q' => [0x5E, 0x5A, 0x50, 0xFF], // squircle inner border
        b'T' => [0x26, 0x24, 0x20, 0xFF], // darker background shadow
        _ => [0x00, 0x00, 0x00, 0x00],
    }
}

fn decode_grid(rows: &[&str], expected_w: usize, expected_h: usize) -> Sprite {
    assert_eq!(rows.len(), expected_h, "sprite height mismatch");
    let mut bgra_premul = Vec::with_capacity(expected_w * expected_h * 4);
    let mut bgra_straight = Vec::with_capacity(expected_w * expected_h * 4);

    for (y, row) in rows.iter().enumerate() {
        let bytes = row.as_bytes();
        assert_eq!(
            bytes.len(),
            expected_w,
            "sprite row {y} width mismatch (got {}, expected {})",
            bytes.len(),
            expected_w
        );
        for &ch in bytes {
            let [r, g, b, a] = color_for(ch);
            bgra_straight.extend_from_slice(&[b, g, r, a]);
            if a == 255 {
                bgra_premul.extend_from_slice(&[b, g, r, 255]);
            } else if a == 0 {
                bgra_premul.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let af = f32::from(a) / 255.0;
                bgra_premul.extend_from_slice(&[
                    (f32::from(b) * af).round() as u8,
                    (f32::from(g) * af).round() as u8,
                    (f32::from(r) * af).round() as u8,
                    a,
                ]);
            }
        }
    }

    Sprite {
        w: expected_w as u32,
        h: expected_h as u32,
        bgra_premul,
        bgra_straight,
    }
}

// 1. Cat behind mini-laptop (20x16)
const GRID_CAT_PC: &[&str] = &[
    "..SS................",
    ".SBBK...SS....SS....",
    ".SRrK..SBEK..KEBS...",
    ".SBBK..SBebSSbeBS...",
    ".SbBK..SBrBbRbBrS...",
    "..SRK..SBrBrBrBrS...",
    "..SBBK.SBBbRbbBBS...",
    "..SRrK.SWaPBbPaWS...",
    "..SBBK.SWAPbbPAWS...",
    "..SBBK.SBBbNNbBBS...",
    "..SBBK.SBBBBBBBBS...",
    "...SBK.KDDDDDDDDK...",
    "...SBK.KDCcCCCCDK...",
    "...SBBKKDCCCCcCDK...",
    "....SSKLLLLLLLLLLK..",
    "......KllllllllllK..",
];

// 2. Cat holding glowing smartphone in paws (20x16)
const GRID_CAT_PHONE: &[&str] = &[
    "..SS................",
    ".SBBK...SS....SS....",
    ".SRrK..SBEK..KEBS...",
    ".SBBK..SBebSSbeBS...",
    ".SbBK..SBrBbRbBrS...",
    "..SRK..SBrBrBrBrS...",
    "..SBBK.SBBbRbbBBS...",
    "..SRrK.SWaPBbPaWS...",
    "..SBBK.SWAPbbPAWS...",
    "..SBBK.SBBbNNbBBS...",
    "..SBBK.SBDDDDDDBS...",
    "...SBK.SBDCcCCDBS...",
    "...SBK.SHDCCCCDHS...",
    "...SBBKSHDCCcCDHS...",
    "....SSKSBDDDDDDBS...",
    "........SSBBBBSS....",
];

// 3. Tray icon: connected (24x24, happy :3 cat wearing big Nothing Headphone (1)-style over-ear headphones)
const GRID_TRAY_CONNECTED: &[&str] = &[
    "........................",
    "......lLLLLLLLLLLl......",
    "....lLWWWWWWWWWWWWLl....",
    "...lLWl..........lWLl...",
    "..lLWl..SS....SS..lWLl..",
    "..lLl..SBeS..SeBS..lLl..",
    "..lLl.SBEeS..SeEBS.lLl..",
    "..lLl.SBEbSSSSbEBS.lLl..",
    ".lLLl.SBBrBRRBrBBS.lLLl.",
    "lLWWLKSBBrBRRBrBBSKLWWLl",
    "lWLLDKBBBbBRRBbBBBKDLWLl",
    "lWKSDBBWAaWbbWaAWBBDSRWl",
    "lWKKDBBWaPWbbWPaWBBDKKWl",
    "lWSSDBBWaPWbbWPaWBBDSSWl",
    "lWKKDBBBWWbbbbWWBBBDKKWl",
    "lWKSDBBBBBbNNbBBBBBDSKWl",
    "lWLLDBBBBBBBBBBBBBBDLLWl",
    "lLWWDBBBBWBWWBWBBBBDWWLl",
    "lLLLDBBBBBWBBWBBBBBDLLLl",
    ".lLLDSBBBBBBBBBBBBSDLLl.",
    "..ll..SSBBBBBBBBSS..ll..",
    "........SSBBBBSS........",
    "..........SSSS..........",
    "........................",
];

// 4. Tray icon: disconnected (24x24, peaceful sleepy cat wearing big muted Nothing headphones)
const GRID_TRAY_DISCONNECTED: &[&str] = &[
    "........................",
    "......gMMMMMMMMMMg......",
    "....gMGGGGGGGGGGGGMg....",
    "...gMGg..........gGMg...",
    "..gMGg..gg....gg..gGMg..",
    "..gGg..gMGg..gGMg..gGg..",
    "..gGg.gMMGg..gGMMg.gGg..",
    "..gGg.gMGggggggGMg.gGg..",
    ".gMMg.gGGGGGGGGGGg.gMMg.",
    "gMGGgbgGGGGGGGGGGgbgGGMg",
    "gMGGgbGGGGGGGGGGGGbgGGMg",
    "gMgGgbGGGGGGGGGGGGbgGgMg",
    "gMgggbGGgggGGgggGGbgggMg",
    "gMGGgbGGGGGGGGGGGGbgGGMg",
    "gMgggbGGGGGGGGGGGGbgggMg",
    "gMgGgbGGGGGMMGGGGGbgGgMg",
    "gMGGgbGGGGGGGGGGGGbgGGMg",
    "gMGGgbGGGGgGGgGGGGbgGGMg",
    "gGGGgbGGGGggggGGGGbgGGGg",
    ".gGGgbGGGGGGGGGGGGbgGGg.",
    "..gg..ggGGGGGGGGgg..gg..",
    "........ggGGGGgg........",
    "..........gggg..........",
    "........................",
];

// 5. App icon portrait (32x32, matching girlfriend's drawing inside warm olive-charcoal squircle)
const GRID_APP_ICON: &[&str] = &[
    "....qqqqqqqqqqqqqqqqqqqqqqqq....",
    "..qqQQQQQQQQQQQQQQQQQQQQQQQQqq..",
    ".qQQQQQQQQQQQQQQQQQQQQQQQQQQQQq.",
    ".qQQQQQQQQQQQQQQQQQQQQQQQQQQQQq.",
    "qQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQq",
    "qQQQQQKKQQQQQQQQQQQQQQQQQQQQQQQq",
    "qQQQQKBBKQQQQQQQQQQQQQQQQQQQQQQq",
    "qQQQKBbBKQQQQQQQQQQQQQQQQQQQQQQq",
    "qQQQKRrRKQQQQQQQQQQQQQQQQQQQQQQq",
    "qQQQKBBBKQQQKKQQQQQQQQQQQQQKKQQq",
    "qQQQKBbBKQQKBBKQQQQQQQQQQQKBBKQq",
    "qQQQKRrRKQQKBEBKQQQQQQQQQKBEBKQq",
    "qQQQKBBBKQQKBeebKQQQQQQQKBeebKQq",
    "qQQQKBbBKQQKBeEbBKKKKKKKBbEeBKQq",
    "qQQQKBbBKQQKBeEBRbBBRBbRBEebBKQq",
    "qQQQKRrRKQQKBEbBrrBbRrBrrBbEBKQq",
    "qQQQKBbBKQQKBBbBrRBBRRbRrBbBBKQq",
    "qQQQKBBBKQQKBBBBbRbBRRbrbBBBBKQq",
    "qQQQKBbBKQQKBBHbBBBbRRbBBHbBBKQq",
    "qQQQKRrRKQQKBBbBBBBBRRBBBBbBBKQq",
    "qQQQKBbBKQQKBBWWWWBbBbBWWWWBBKQq",
    "qQQQKBBBKQQKBWAWPAWbBbWAWPAWBKQq",
    "qQQQKBbBKQQKBWaPPaWbBbWaPPaWBKQq",
    "qQQQKRrRKQQKBWWAAWWbBbWWAAWWBKQq",
    "qQQQKBbBKQQKBBWWWWBBBBBWWWWBBKQq",
    "qQQQKBBBKQQKBBBBBBbNNNbBBBBBBKQq",
    "qQQQKBbBKQQKBBBBBFBBFBBFBBBBBKQq",
    "qQQQTTTTKQQKBBBBBBFFBFFBBBBBBKQq",
    ".qTTTTTTTTTTTTTTTTTTTTTTTTTTTTq.",
    ".qTTTTTTTTTTTTTTTTTTTTTTTTTTTTq.",
    "..qqTTTTTTTTTTTTTTTTTTTTTTTTqq..",
    "....qqqqqqqqqqqqqqqqqqqqqqqq....",
];

pub fn cat_pc() -> Sprite {
    decode_grid(GRID_CAT_PC, 20, 16)
}

pub fn cat_phone() -> Sprite {
    decode_grid(GRID_CAT_PHONE, 20, 16)
}

pub fn tray_connected() -> Sprite {
    decode_grid(GRID_TRAY_CONNECTED, 24, 24)
}

pub fn tray_disconnected() -> Sprite {
    decode_grid(GRID_TRAY_DISCONNECTED, 24, 24)
}

pub fn app_icon() -> Sprite {
    decode_grid(GRID_APP_ICON, 32, 32)
}

/// Uploads a Sprite into a Direct2D bitmap ready for nearest-neighbor drawing.
pub fn create_d2d_bitmap(
    rt: &ID2D1DCRenderTarget,
    sprite: &Sprite,
) -> Result<ID2D1Bitmap, String> {
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let size = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
        width: sprite.w,
        height: sprite.h,
    };
    unsafe {
        rt.CreateBitmap(size, Some(sprite.bgra_premul.as_ptr().cast()), sprite.w * 4, &props)
            .map_err(|e| format!("CreateBitmap failed: {e}"))
    }
}

/// Helper to create a crisp pixel-art D2D rectangle destination snapped to DIPs.
pub fn rect_at(x: f32, y: f32, w: f32, h: f32) -> windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
    let _ = Vector2::default();
    windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

/// Encodes straight BGRA pixels into a PNG byte vector in memory via WIC.
fn encode_png_bytes(w: u32, h: u32, bgra_straight: &[u8]) -> Result<Vec<u8>, String> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory: {e}"))?;
        let istream = CreateStreamOnHGlobal(Default::default(), true)
            .map_err(|e| format!("CreateStreamOnHGlobal: {e}"))?;

        let encoder = factory
            .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())
            .map_err(|e| format!("WIC CreateEncoder: {e}"))?;
        encoder
            .Initialize(&istream, WICBitmapEncoderNoCache)
            .map_err(|e| format!("WIC encoder Initialize: {e}"))?;

        let mut frame = None;
        encoder
            .CreateNewFrame(&mut frame, std::ptr::null_mut())
            .map_err(|e| format!("WIC CreateNewFrame: {e}"))?;
        let frame = frame.ok_or("WIC frame was None")?;
        frame
            .Initialize(None)
            .map_err(|e| format!("WIC frame Initialize: {e}"))?;
        frame
            .SetSize(w, h)
            .map_err(|e| format!("WIC SetSize: {e}"))?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        frame
            .SetPixelFormat(&mut fmt)
            .map_err(|e| format!("WIC SetPixelFormat: {e}"))?;
        frame
            .WritePixels(h, w * 4, bgra_straight)
            .map_err(|e| format!("WIC WritePixels: {e}"))?;
        frame
            .Commit()
            .map_err(|e| format!("WIC frame Commit: {e}"))?;
        encoder
            .Commit()
            .map_err(|e| format!("WIC encoder Commit: {e}"))?;

        // Read PNG bytes back from IStream
        let mut end_pos = 0u64;
        istream
            .Seek(0, STREAM_SEEK_SET, Some(&mut end_pos))
            .map_err(|e| format!("IStream Seek(SET): {e}"))?;

        let mut out = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let mut read = 0u32;
            let hr = istream.Read(chunk.as_mut_ptr().cast(), chunk.len() as u32, Some(&mut read));
            if hr.is_err() || read == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..read as usize]);
        }
        Ok(out)
    }
}

/// Writes a PNG file directly from straight BGRA pixel data.
pub fn write_png_file(path: &str, w: u32, h: u32, bgra_straight: &[u8]) -> Result<(), String> {
    let bytes = encode_png_bytes(w, h, bgra_straight)?;
    std::fs::write(path, bytes).map_err(|e| format!("write {path}: {e}"))
}

/// Resamples a straight BGRA sprite to a smaller size via simple area/box averaging.
fn downscale_box_bgra_straight(sp: &Sprite, dst_w: u32, dst_h: u32) -> (u32, u32, Vec<u8>) {
    let mut out = vec![0u8; (dst_w * dst_h * 4) as usize];
    for dy in 0..dst_h {
        let sy0 = (dy * sp.h) as f32 / dst_h as f32;
        let sy1 = ((dy + 1) * sp.h) as f32 / dst_h as f32;
        for dx in 0..dst_w {
            let sx0 = (dx * sp.w) as f32 / dst_w as f32;
            let sx1 = ((dx + 1) * sp.w) as f32 / dst_w as f32;
            let mut sum = [0.0f32; 4];
            let mut wsum = 0.0f32;
            for sy in sy0.floor() as u32..(sy1.ceil() as u32).min(sp.h) {
                let wy = (sy1.min((sy + 1) as f32) - sy0.max(sy as f32)).max(0.0);
                for sx in sx0.floor() as u32..(sx1.ceil() as u32).min(sp.w) {
                    let wx = (sx1.min((sx + 1) as f32) - sx0.max(sx as f32)).max(0.0);
                    let w = wx * wy;
                    if w <= 0.0 {
                        continue;
                    }
                    let si = ((sy * sp.w + sx) as usize) * 4;
                    let a = f32::from(sp.bgra_straight[si + 3]) / 255.0;
                    sum[0] += f32::from(sp.bgra_straight[si]) * a * w;
                    sum[1] += f32::from(sp.bgra_straight[si + 1]) * a * w;
                    sum[2] += f32::from(sp.bgra_straight[si + 2]) * a * w;
                    sum[3] += a * w;
                    wsum += w;
                }
            }
            let di = ((dy * dst_w + dx) as usize) * 4;
            if wsum > 0.0 && sum[3] > 0.0001 {
                let avg_a = (sum[3] / wsum).clamp(0.0, 1.0);
                out[di] = (sum[0] / sum[3]).clamp(0.0, 255.0).round() as u8;
                out[di + 1] = (sum[1] / sum[3]).clamp(0.0, 255.0).round() as u8;
                out[di + 2] = (sum[2] / sum[3]).clamp(0.0, 255.0).round() as u8;
                out[di + 3] = (avg_a * 255.0).round() as u8;
            }
        }
    }
    (dst_w, dst_h, out)
}

/// Nearest-neighbor integer upscale centered on a square transparent canvas.
fn scale_nearest_centered(sp: &Sprite, factor: u32, canvas: u32) -> (u32, u32, Vec<u8>) {
    let f = factor.max(1);
    let sw = sp.w * f;
    let sh = sp.h * f;
    let ox = (canvas.saturating_sub(sw)) / 2;
    let oy = (canvas.saturating_sub(sh)) / 2;
    let mut out = vec![0u8; (canvas * canvas * 4) as usize];
    for y in 0..sh.min(canvas) {
        let sy = (y / f) as usize;
        for x in 0..sw.min(canvas) {
            let sx = (x / f) as usize;
            let si = (sy * sp.w as usize + sx) * 4;
            let tx = ox + x;
            let ty = oy + y;
            if tx < canvas && ty < canvas {
                let di = ((ty * canvas + tx) as usize) * 4;
                out[di..di + 4].copy_from_slice(&sp.bgra_straight[si..si + 4]);
            }
        }
    }
    (canvas, canvas, out)
}

/// Exports a multi-resolution PNG-compressed Windows `.ico` file using the happy cat
/// in big Nothing Headphone (1) headphones at every standard size so Explorer, shortcuts,
/// taskbar, and system tray all display the exact same icon.
/// Sizes: 16x16, 24x24, 48x48, 96x96, 256x256.
pub fn export_app_ico(path: &str) -> Result<(), String> {
    let tray = tray_connected();

    let (w16, h16, px16) = downscale_box_bgra_straight(&tray, 16, 16);
    let (w24, h24, px24) = tray.upscale_bgra_straight(1);
    let (w48, h48, px48) = tray.upscale_bgra_straight(2);
    let (w96, h96, px96) = tray.upscale_bgra_straight(4);
    let (w256, h256, px256) = scale_nearest_centered(&tray, 10, 256);

    let entries = [
        (w16, h16, encode_png_bytes(w16, h16, &px16)?),
        (w24, h24, encode_png_bytes(w24, h24, &px24)?),
        (w48, h48, encode_png_bytes(w48, h48, &px48)?),
        (w96, h96, encode_png_bytes(w96, h96, &px96)?),
        (w256, h256, encode_png_bytes(w256, h256, &px256)?),
    ];

    let mut ico = Vec::new();
    // ICONDIR header (6 bytes)
    ico.extend_from_slice(&0u16.to_le_bytes()); // reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // type = 1 (icon)
    ico.extend_from_slice(&(entries.len() as u16).to_le_bytes());

    let mut offset = 6u32 + (entries.len() as u32) * 16u32;
    for (w, h, png) in &entries {
        ico.push(if *w >= 256 { 0 } else { *w as u8 });
        ico.push(if *h >= 256 { 0 } else { *h as u8 });
        ico.push(0); // color count
        ico.push(0); // reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // bpp
        ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }

    for (_, _, png) in &entries {
        ico.extend_from_slice(png);
    }

    std::fs::write(path, ico).map_err(|e| format!("write ico {path}: {e}"))
}

/// Renders a visual sprite sheet of all 5 cat pixel-art sprites (plus real 1x tray scale)
/// on both dark and light backgrounds.
pub fn render_icons_preview_png(out_path: &str) -> Result<(), String> {
    let cw: u32 = 620;
    let ch: u32 = 240;
    let mut canvas = vec![0u8; (cw * ch * 4) as usize];

    let fill_rect = |buf: &mut [u8], x0: u32, y0: u32, w: u32, h: u32, rgb: [u8; 3]| {
        for y in y0..(y0 + h).min(ch) {
            for x in x0..(x0 + w).min(cw) {
                let i = ((y * cw + x) as usize) * 4;
                buf[i] = rgb[2];
                buf[i + 1] = rgb[1];
                buf[i + 2] = rgb[0];
                buf[i + 3] = 255;
            }
        }
    };

    // Top half dark (#18181B), bottom half light (#E5E7EB)
    fill_rect(&mut canvas, 0, 0, cw, ch / 2, [0x18, 0x18, 0x1B]);
    fill_rect(&mut canvas, 0, ch / 2, cw, ch / 2, [0xE5, 0xE7, 0xEB]);

    let blit_nearest = |buf: &mut [u8], sp: &Sprite, dx: u32, dy: u32, scale: u32| {
        for sy in 0..sp.h {
            for sx in 0..sp.w {
                let si = ((sy * sp.w + sx) as usize) * 4;
                let sb = sp.bgra_straight[si];
                let sg = sp.bgra_straight[si + 1];
                let sr = sp.bgra_straight[si + 2];
                let sa = sp.bgra_straight[si + 3];
                if sa == 0 {
                    continue;
                }
                let af = f32::from(sa) / 255.0;
                for py in 0..scale {
                    for px in 0..scale {
                        let tx = dx + sx * scale + px;
                        let ty = dy + sy * scale + py;
                        if tx >= cw || ty >= ch {
                            continue;
                        }
                        let di = ((ty * cw + tx) as usize) * 4;
                        buf[di] = (f32::from(sb) * af + f32::from(buf[di]) * (1.0 - af)).round() as u8;
                        buf[di + 1] =
                            (f32::from(sg) * af + f32::from(buf[di + 1]) * (1.0 - af)).round() as u8;
                        buf[di + 2] =
                            (f32::from(sr) * af + f32::from(buf[di + 2]) * (1.0 - af)).round() as u8;
                        buf[di + 3] = 255;
                    }
                }
            }
        }
    };

    let list = [
        (cat_pc(), 20u32, 4u32),
        (cat_phone(), 118u32, 4u32),
        (tray_connected(), 220u32, 3u32),
        (tray_disconnected(), 308u32, 3u32),
        (app_icon(), 400u32, 3u32),
        // Real 1x (24x24) tray icon preview
        (tray_connected(), 524u32, 1u32),
        (tray_disconnected(), 564u32, 1u32),
    ];

    for (sp, x, sc) in &list {
        let sh = sp.h * *sc;
        let y_dark = (ch / 2 - sh) / 2;
        let y_light = ch / 2 + (ch / 2 - sh) / 2;
        blit_nearest(&mut canvas, sp, *x, y_dark, *sc);
        blit_nearest(&mut canvas, sp, *x, y_light, *sc);
    }

    write_png_file(out_path, cw, ch, &canvas)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_sprites_have_valid_dimensions_and_pixels() {
        let cases = [
            (cat_pc(), 20, 16),
            (cat_phone(), 20, 16),
            (tray_connected(), 24, 24),
            (tray_disconnected(), 24, 24),
            (app_icon(), 32, 32),
        ];
        for (sp, ew, eh) in cases {
            assert_eq!(sp.w, ew);
            assert_eq!(sp.h, eh);
            assert_eq!(sp.bgra_premul.len(), (ew * eh * 4) as usize);
            assert_eq!(sp.bgra_straight.len(), (ew * eh * 4) as usize);
            let opaque = sp.bgra_straight.chunks_exact(4).filter(|p| p[3] > 0).count();
            assert!(opaque > 50, "sprite {ew}x{eh} has too few opaque pixels");
        }
    }
}
