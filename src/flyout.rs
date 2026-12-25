//! Native Win32 + Direct2D (software) Flyout Window with Acrylic blur, dynamic wallpaper theme,
//! multi-monitor/PerMonitorV2 DPI positioning, and L/R/Case battery indicators.

use std::ffi::c_void;
use std::mem::size_of;
use std::time::Instant;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows_numerics::Vector2;
use windows::Win32::Graphics::Direct2D::{
    D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory,
    ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint, GetMonitorInfoW,
    HBITMAP, HDC, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, PAINTSTRUCT, SRCCOPY, SelectObject,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    IWICImagingFactory, WICBitmapEncoderNoCache,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW,
    GWLP_USERDATA, IDC_ARROW, IDC_HAND, IsWindowVisible, LoadCursorW, PostMessageW,
    RegisterClassW, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SetCursor,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_PAINT, WM_SETCURSOR, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::{HSTRING, w};

use crate::protocol::{AncMode, BatteryState, MAX_BASS_LEVEL};
use crate::theme::Theme;

// Logical design coordinates (scaled cleanly by K to match WPF Viewbox look + room for Case bar)
const DESIGN_W: f32 = 232.0;
const DESIGN_H: f32 = 178.0;
const FLYOUT_DIP_W: f32 = 380.0;
const FLYOUT_DIP_H: f32 = FLYOUT_DIP_W * (DESIGN_H / DESIGN_W);
const K: f32 = FLYOUT_DIP_W / DESIGN_W;

// Custom actions sent back to the main tray window
pub const ACTION_AUDIO_SWITCH: usize = 1;
pub const ACTION_ANC_HIGH: usize = 2;
pub const ACTION_ANC_TRANS: usize = 3;
pub const ACTION_ANC_OFF: usize = 4;
pub const ACTION_BASS_TOGGLE: usize = 5;
pub const ACTION_BASS_LEVEL_BASE: usize = 10; // 10..=15
pub const ACTION_FLYOUT_SHOWN: usize = 20;

#[derive(Clone, Copy, Default)]
struct HitRect {
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

impl HitRect {
    fn from_d2d(rc: D2D_RECT_F) -> Self {
        Self {
            l: rc.left,
            t: rc.top,
            r: rc.right,
            b: rc.bottom,
        }
    }

    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.l && x <= self.r && y >= self.t && y <= self.b
    }
}

#[derive(Default)]
struct LayoutHits {
    audio_switch: HitRect,
    seg_noise: HitRect,
    seg_trans: HitRect,
    seg_off: HitRect,
    bass_toggle: HitRect,
    bass_slider: HitRect,
}

impl LayoutHits {
    fn is_interactive(&self, x: f32, y: f32) -> bool {
        self.audio_switch.contains(x, y)
            || self.seg_noise.contains(x, y)
            || self.seg_trans.contains(x, y)
            || self.seg_off.contains(x, y)
            || self.bass_toggle.contains(x, y)
            || self.bass_slider.contains(x, y)
    }
}

#[derive(Clone)]
pub struct FlyoutState {
    pub device_name: String,
    pub status: String,
    pub battery: BatteryState,
    pub anc: Option<AncMode>,
    pub bass_on: bool,
    pub bass_level: u8,
    pub phone_audio: bool,
    pub theme: Theme,
}

impl Default for FlyoutState {
    fn default() -> Self {
        Self {
            device_name: "CMF Buds".to_string(),
            status: "Отключено".to_string(),
            battery: BatteryState::default(),
            anc: None,
            bass_on: false,
            bass_level: 0,
            phone_audio: false,
            theme: Theme::default(),
        }
    }
}

struct DibBuffer {
    dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl DibBuffer {
    fn new(w: i32, h: i32) -> Result<Self, String> {
        let w = w.max(1);
        let h = h.max(1);
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                .map_err(|e| format!("CreateDIBSection failed: {e}"))?;
            let old_obj = SelectObject(dc, bitmap.into());
            Ok(Self {
                dc,
                bitmap,
                old_obj,
                bits: bits.cast(),
                w,
                h,
            })
        }
    }
}

impl Drop for DibBuffer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old_obj);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Renderer {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    dash_style: ID2D1StrokeStyle,
    fmt_name: IDWriteTextFormat,
    fmt_status: IDWriteTextFormat,
    fmt_bat_label: IDWriteTextFormat,
    fmt_bat_pct: IDWriteTextFormat,
    fmt_small_left: IDWriteTextFormat,
    fmt_emoji: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
    fmt_section: IDWriteTextFormat,
    fmt_seg_label: IDWriteTextFormat,
}

impl Renderer {
    fn new() -> Result<Self, String> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|e| format!("D2D1CreateFactory: {e}"))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory: {e}"))?;

            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: Default::default(),
                minLevel: Default::default(),
            };
            let rt = d2d
                .CreateDCRenderTarget(&rt_props)
                .map_err(|e| format!("CreateDCRenderTarget: {e}"))?;

            let dash_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                dashStyle: D2D1_DASH_STYLE_CUSTOM,
                ..Default::default()
            };
            let dash_style = d2d
                .CreateStrokeStyle(&dash_props, Some(&[0.0, 2.0]))
                .map_err(|e| format!("CreateStrokeStyle: {e}"))?;

            let make_fmt = |family: &str,
                            size: f32,
                            weight,
                            halign,
                            wrap|
             -> Result<IDWriteTextFormat, String> {
                let f = dwrite
                    .CreateTextFormat(
                        &HSTRING::from(family),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size * K,
                        w!("ru-RU"),
                    )
                    .map_err(|e| format!("CreateTextFormat({family}): {e}"))?;
                let _ = f.SetTextAlignment(halign);
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = f.SetWordWrapping(wrap);
                Ok(f)
            };

            Ok(Self {
                fmt_name: make_fmt(
                    "Segoe UI",
                    12.0,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_WORD_WRAPPING_NO_WRAP,
                )?,
                fmt_status: make_fmt(
                    "Segoe UI",
                    8.0,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_WORD_WRAPPING_NO_WRAP,
                )?,
                fmt_bat_label: make_fmt(
                    "Segoe UI",
                    7.2,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_WORD_WRAPPING_NO_WRAP,
                )?,
                fmt_bat_pct: make_fmt(
                    "Segoe UI",
                    7.2,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                    DWRITE_WORD_WRAPPING_NO_WRAP,
                )?,
                fmt_small_left: make_fmt(
                    "Segoe UI",
                    8.0,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_WORD_WRAPPING_NO_WRAP,
                )?,
                fmt_emoji: make_fmt(
                    "Segoe UI Emoji",
                    10.5,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_WORD_WRAPPING_NO_WRAP,
                )?,
                fmt_btn: make_fmt(
                    "Segoe UI",
                    7.2,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_WORD_WRAPPING_NO_WRAP,
                )?,
                fmt_section: make_fmt(
                    "Segoe UI",
                    10.0,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_WORD_WRAPPING_NO_WRAP,
                )?,
                fmt_seg_label: make_fmt(
                    "Segoe UI",
                    6.2,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_WORD_WRAPPING_WRAP,
                )?,
                d2d,
                dwrite,
                rt,
                dash_style,
            })
        }
    }

    fn draw_into(&self, dib: &DibBuffer, scale: f32, state: &FlyoutState) -> LayoutHits {
        let _ = &self.d2d;
        let _ = &self.dwrite;
        let mut hits = LayoutHits::default();

        unsafe {
            let bind_rc = RECT {
                left: 0,
                top: 0,
                right: dib.w,
                bottom: dib.h,
            };
            if self.rt.BindDC(dib.dc, &bind_rc).is_err() {
                return hits;
            }
            self.rt.SetDpi(96.0 * scale, 96.0 * scale);
            self.rt.BeginDraw();
            self.rt.Clear(Some(&rgba_f(0, 0, 0, 0)));

            let brush = |c: D2D1_COLOR_F| -> Option<ID2D1SolidColorBrush> {
                self.rt.CreateSolidColorBrush(&c, None).ok()
            };

            let w = FLYOUT_DIP_W;
            let h = FLYOUT_DIP_H;
            let pad = 8.0 * K;

            let c_white = rgba_f(255, 255, 255, 255);
            let c_white70 = rgba_f(255, 255, 255, 0xB3);
            let c_track = rgba_f(0x2B, 0x2F, 0x33, 255);
            let c_inset = rgba_f(0, 0, 0, 0x66);
            let c_dot = rgba_f(0xA9, 0xAE, 0xB2, 255);
            let c_border = rgba_f(255, 255, 255, 0x26);
            let c_accent = rgb_f(state.theme.accent);
            let c_contrast = rgb_f(state.theme.contrast);
            let c_card = rgba_f(
                state.theme.card_bg[0],
                state.theme.card_bg[1],
                state.theme.card_bg[2],
                state.theme.card_bg[3],
            );
            let c_subtle = rgba_f(
                state.theme.accent_subtle[0],
                state.theme.accent_subtle[1],
                state.theme.accent_subtle[2],
                state.theme.accent_subtle[3],
            );

            let Some(b_white) = brush(c_white) else {
                let _ = self.rt.EndDraw(None, None);
                return hits;
            };
            let b_white70 = brush(c_white70).unwrap_or_else(|| b_white.clone());
            let b_track = brush(c_track).unwrap_or_else(|| b_white.clone());
            let b_inset = brush(c_inset).unwrap_or_else(|| b_white.clone());
            let b_dot = brush(c_dot).unwrap_or_else(|| b_white.clone());
            let b_border = brush(c_border).unwrap_or_else(|| b_white.clone());
            let b_accent = brush(c_accent).unwrap_or_else(|| b_white.clone());
            let b_contrast = brush(c_contrast).unwrap_or_else(|| b_white.clone());
            let b_card = brush(c_card).unwrap_or_else(|| b_white.clone());
            let b_subtle = brush(c_subtle).unwrap_or_else(|| b_white.clone());

            // ===== MainCard background + border =====
            let card_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.5,
                    top: 0.5,
                    right: w - 0.5,
                    bottom: h - 0.5,
                },
                radiusX: 12.0 * K,
                radiusY: 12.0 * K,
            };
            self.rt.FillRoundedRectangle(&card_rr, &b_card);
            self.rt.DrawRoundedRectangle(&card_rr, &b_border, 1.0, None);

            let inner_l = pad;
            let inner_r = w - pad;
            let inner_w = inner_r - inner_l;

            // ===== Row 0: Header (Device name + status | L, R, Кейс batteries) =====
            let row0_top = pad;
            let bat_case_w = 40.0 * K;
            let bat_bud_w = 31.0 * K;
            let bat_gap = 6.0 * K;
            let total_bat_w = bat_bud_w * 2.0 + bat_case_w + bat_gap * 2.0;
            let bat_start_x = inner_r - total_bat_w;

            let name_rc = D2D_RECT_F {
                left: inner_l,
                top: row0_top,
                right: bat_start_x - 6.0 * K,
                bottom: row0_top + 16.0 * K,
            };
            self.draw_text(&state.device_name, &self.fmt_name, &name_rc, &b_white, false);

            let status_rc = D2D_RECT_F {
                left: inner_l,
                top: row0_top + 15.0 * K,
                right: bat_start_x - 6.0 * K,
                bottom: row0_top + 26.0 * K,
            };
            self.draw_text(&state.status, &self.fmt_status, &status_rc, &b_white70, false);

            // Battery columns: L, R, Кейс
            let bat_cols = [
                (
                    bat_start_x,
                    bat_bud_w,
                    "L",
                    state.battery.left_pct,
                    state.battery.left_charging,
                ),
                (
                    bat_start_x + bat_bud_w + bat_gap,
                    bat_bud_w,
                    "R",
                    state.battery.right_pct,
                    state.battery.right_charging,
                ),
                (
                    bat_start_x + (bat_bud_w + bat_gap) * 2.0,
                    bat_case_w,
                    "Кейс",
                    state.battery.case_pct,
                    state.battery.case_charging,
                ),
            ];
            let bat_y = row0_top + 5.0 * K;
            for (x, col_w, label, pct, charging) in bat_cols {
                let lbl_text = if charging {
                    format!("{label}⚡")
                } else {
                    label.to_string()
                };
                let pct_text = match pct {
                    Some(v) => format!("{v}%"),
                    None => "—".to_string(),
                };
                let lbl_rc = D2D_RECT_F {
                    left: x,
                    top: bat_y,
                    right: x + col_w,
                    bottom: bat_y + 10.5 * K,
                };
                self.draw_text(&lbl_text, &self.fmt_bat_label, &lbl_rc, &b_white, true);
                self.draw_text(&pct_text, &self.fmt_bat_pct, &lbl_rc, &b_white, false);

                let bar_y = bat_y + 13.0 * K;
                let bar_h = 2.4 * K;
                let track_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x,
                        top: bar_y,
                        right: x + col_w,
                        bottom: bar_y + bar_h,
                    },
                    radiusX: bar_h * 0.5,
                    radiusY: bar_h * 0.5,
                };
                self.rt.FillRoundedRectangle(&track_rr, &b_track);

                if let Some(v) = pct {
                    let frac = (f32::from(v) / 100.0).clamp(0.0, 1.0);
                    let fill_w = (col_w * frac).max(if v > 0 { bar_h } else { 0.0 });
                    if fill_w > 0.1 {
                        let fill_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: x,
                                top: bar_y,
                                right: x + fill_w,
                                bottom: bar_y + bar_h,
                            },
                            radiusX: bar_h * 0.5,
                            radiusY: bar_h * 0.5,
                        };
                        self.rt.FillRoundedRectangle(&fill_rr, &b_accent);
                    }
                }
            }

            // ===== Row 1: Dual connection / Audio source switch =====
            let row1_top = row0_top + 35.0 * K;
            let row1_h = 23.0 * K;
            let audio_rc = D2D_RECT_F {
                left: inner_l,
                top: row1_top,
                right: inner_r,
                bottom: row1_top + row1_h,
            };
            let audio_rr = D2D1_ROUNDED_RECT {
                rect: audio_rc,
                radiusX: 8.0 * K,
                radiusY: 8.0 * K,
            };
            if state.phone_audio {
                self.rt.FillRoundedRectangle(&audio_rr, &b_subtle);
                self.rt.DrawRoundedRectangle(&audio_rr, &b_accent, 1.0, None);
            } else {
                self.rt.FillRoundedRectangle(&audio_rr, &b_inset);
            }
            hits.audio_switch = HitRect::from_d2d(audio_rc);

            let lbl_audio_rc = D2D_RECT_F {
                left: inner_l + 6.5 * K,
                top: row1_top,
                right: inner_l + 78.0 * K,
                bottom: row1_top + row1_h,
            };
            self.draw_text("Источник звука:", &self.fmt_small_left, &lbl_audio_rc, &b_white70, false);

            let emoji_rc = D2D_RECT_F {
                left: inner_l + 68.0 * K,
                top: row1_top,
                right: inner_l + 92.0 * K,
                bottom: row1_top + row1_h,
            };
            let emoji = if state.phone_audio { "📱" } else { "💻" };
            self.draw_text(emoji, &self.fmt_emoji, &emoji_rc, &b_white, true);

            let btn_w = if state.phone_audio { 68.0 * K } else { 78.0 * K };
            let btn_h = 14.5 * K;
            let btn_rc = D2D_RECT_F {
                left: inner_r - 6.0 * K - btn_w,
                top: row1_top + (row1_h - btn_h) * 0.5,
                right: inner_r - 6.0 * K,
                bottom: row1_top + (row1_h + btn_h) * 0.5,
            };
            let btn_rr = D2D1_ROUNDED_RECT {
                rect: btn_rc,
                radiusX: 4.0 * K,
                radiusY: 4.0 * K,
            };
            if state.phone_audio {
                self.rt.FillRoundedRectangle(&btn_rr, &b_accent);
                self.draw_text("Вернуть на ПК", &self.fmt_btn, &btn_rc, &b_contrast, false);
            } else {
                self.rt.FillRoundedRectangle(&btn_rr, &b_subtle);
                self.draw_text("Отдать телефону", &self.fmt_btn, &btn_rc, &b_white, false);
            }

            // ===== Row 2: Noise control =====
            let row2_top = row1_top + row1_h + 10.0 * K;
            let nc_title_rc = D2D_RECT_F {
                left: inner_l,
                top: row2_top,
                right: inner_r,
                bottom: row2_top + 13.0 * K,
            };
            self.draw_text("Управление шумом", &self.fmt_section, &nc_title_rc, &b_white, false);

            let seg_top = row2_top + 18.0 * K;
            let seg_h = 20.0 * K;
            let seg_track_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: inner_l,
                    top: seg_top,
                    right: inner_r,
                    bottom: seg_top + seg_h,
                },
                radiusX: 10.0 * K,
                radiusY: 10.0 * K,
            };
            self.rt.FillRoundedRectangle(&seg_track_rr, &b_inset);

            let seg_pad = 2.0 * K;
            let seg_w = (inner_w - seg_pad * 2.0) / 3.0;
            let nc_on = state.anc.is_some_and(AncMode::is_anc_on);
            let tr_on = state.anc == Some(AncMode::Transparency);
            let off_on = state.anc == Some(AncMode::Off);

            let seg_defs = [
                (0, nc_on, "Шумоподавление"),
                (1, tr_on, "Прозрачность"),
                (2, off_on, "Выкл"),
            ];
            for (idx, active, caption) in seg_defs {
                let sl = inner_l + seg_pad + seg_w * idx as f32;
                let src = D2D_RECT_F {
                    left: sl,
                    top: seg_top + seg_pad,
                    right: sl + seg_w,
                    bottom: seg_top + seg_h - seg_pad,
                };
                match idx {
                    0 => hits.seg_noise = HitRect::from_d2d(src),
                    1 => hits.seg_trans = HitRect::from_d2d(src),
                    _ => hits.seg_off = HitRect::from_d2d(src),
                }
                if active {
                    let pill = D2D1_ROUNDED_RECT {
                        rect: src,
                        radiusX: 9.0 * K,
                        radiusY: 9.0 * K,
                    };
                    self.rt.FillRoundedRectangle(&pill, &b_accent);
                }
                let icon_brush = if active { &b_contrast } else { &b_white };
                let cx = (src.left + src.right) * 0.5;
                let cy = (src.top + src.bottom) * 0.5;
                let ring = D2D1_ELLIPSE {
                    point: Vector2 { X: cx, Y: cy },
                    radiusX: 4.5 * K,
                    radiusY: 4.5 * K,
                };
                let dot = D2D1_ELLIPSE {
                    point: Vector2 { X: cx, Y: cy },
                    radiusX: 1.2 * K,
                    radiusY: 1.2 * K,
                };
                match idx {
                    0 => {
                        self.rt.DrawEllipse(&ring, icon_brush, 0.95 * K, None);
                        self.rt.FillEllipse(&dot, icon_brush);
                    }
                    1 => {
                        self.rt.DrawEllipse(&ring, icon_brush, 1.15 * K, &self.dash_style);
                        self.rt.FillEllipse(&dot, icon_brush);
                    }
                    _ => {
                        self.rt.DrawEllipse(&ring, icon_brush, 0.95 * K, None);
                        let d = 3.2 * K;
                        self.rt.DrawLine(
                            Vector2 { X: cx - d, Y: cy + d },
                            Vector2 { X: cx + d, Y: cy - d },
                            icon_brush,
                            0.95 * K,
                            None,
                        );
                    }
                }

                let cap_rc = D2D_RECT_F {
                    left: sl,
                    top: seg_top + seg_h + 2.5 * K,
                    right: sl + seg_w,
                    bottom: seg_top + seg_h + 12.0 * K,
                };
                self.draw_text(caption, &self.fmt_seg_label, &cap_rc, &b_white, false);
            }

            // ===== Row 3: Ultra Bass =====
            let row3_top = seg_top + seg_h + 17.5 * K;
            let ub_title_rc = D2D_RECT_F {
                left: inner_l,
                top: row3_top,
                right: inner_r - 30.0 * K,
                bottom: row3_top + 13.0 * K,
            };
            self.draw_text("Ультра бас", &self.fmt_section, &ub_title_rc, &b_white, false);

            let tog_w = 21.5 * K;
            let tog_h = 12.0 * K;
            let tog_rc = D2D_RECT_F {
                left: inner_r - tog_w,
                top: row3_top + 0.5 * K,
                right: inner_r,
                bottom: row3_top + 0.5 * K + tog_h,
            };
            hits.bass_toggle = HitRect {
                l: tog_rc.left - 4.0 * K,
                t: tog_rc.top - 4.0 * K,
                r: tog_rc.right + 4.0 * K,
                b: tog_rc.bottom + 4.0 * K,
            };
            let tog_rr = D2D1_ROUNDED_RECT {
                rect: tog_rc,
                radiusX: tog_h * 0.5,
                radiusY: tog_h * 0.5,
            };
            self.rt
                .FillRoundedRectangle(&tog_rr, if state.bass_on { &b_accent } else { &b_inset });
            let knob_r = 4.75 * K;
            let knob_pad = 1.3 * K;
            let knob_cx = if state.bass_on {
                tog_rc.right - knob_pad - knob_r
            } else {
                tog_rc.left + knob_pad + knob_r
            };
            let knob_cy = (tog_rc.top + tog_rc.bottom) * 0.5;
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2 {
                        X: knob_cx,
                        Y: knob_cy,
                    },
                    radiusX: knob_r,
                    radiusY: knob_r,
                },
                if state.bass_on { &b_contrast } else { &b_white },
            );

            // Bass slider track
            let sld_top = row3_top + 18.0 * K;
            let sld_h = 18.0 * K;
            let sld_rc = D2D_RECT_F {
                left: inner_l,
                top: sld_top,
                right: inner_r,
                bottom: sld_top + sld_h,
            };
            hits.bass_slider = HitRect::from_d2d(sld_rc);

            let alpha_mult = if state.bass_on { 1.0 } else { 0.35 };
            let b_sld_bg = brush(rgba_f(0, 0, 0, (0x66 as f32 * alpha_mult) as u8))
                .unwrap_or_else(|| b_inset.clone());
            let b_sld_fill = brush(D2D1_COLOR_F {
                r: c_accent.r,
                g: c_accent.g,
                b: c_accent.b,
                a: alpha_mult,
            })
            .unwrap_or_else(|| b_accent.clone());
            let b_sld_dot = brush(D2D1_COLOR_F {
                r: c_dot.r,
                g: c_dot.g,
                b: c_dot.b,
                a: alpha_mult,
            })
            .unwrap_or_else(|| b_dot.clone());

            let sld_rr = D2D1_ROUNDED_RECT {
                rect: sld_rc,
                radiusX: 9.0 * K,
                radiusY: 9.0 * K,
            };
            self.rt.FillRoundedRectangle(&sld_rr, &b_sld_bg);

            let level = state.bass_level.min(MAX_BASS_LEVEL);
            if level > 0 {
                let inset = 2.0 * K;
                let max_fill_w = inner_w - inset * 2.0;
                let fill_w = (max_fill_w * (f32::from(level) / f32::from(MAX_BASS_LEVEL)))
                    .max((sld_h - inset * 2.0).min(max_fill_w));
                let fill_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: inner_l + inset,
                        top: sld_top + inset,
                        right: inner_l + inset + fill_w,
                        bottom: sld_top + sld_h - inset,
                    },
                    radiusX: 7.0 * K,
                    radiusY: 7.0 * K,
                };
                self.rt.FillRoundedRectangle(&fill_rr, &b_sld_fill);
            }

            let step = inner_w / 5.0;
            for i in 0..5 {
                let dx = inner_l + step * (i as f32 + 0.5);
                let dy = sld_top + sld_h * 0.5;
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 { X: dx, Y: dy },
                        radiusX: 1.5 * K,
                        radiusY: 1.5 * K,
                    },
                    &b_sld_dot,
                );
            }

            let _ = self.rt.EndDraw(None, None);
        }

        hits
    }

    unsafe fn draw_text(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: &D2D_RECT_F,
        brush: &ID2D1SolidColorBrush,
        color_font: bool,
    ) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let opts = if color_font {
            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP
        } else {
            D2D1_DRAW_TEXT_OPTIONS_CLIP
        };
        unsafe {
            self.rt.DrawText(&wide, fmt, rect, brush, opts, Default::default());
        }
    }
}

fn rgb_f(rgb: [u8; 3]) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(rgb[0]) / 255.0,
        g: f32::from(rgb[1]) / 255.0,
        b: f32::from(rgb[2]) / 255.0,
        a: 1.0,
    }
}

fn rgba_f(r: u8, g: u8, b: u8, a: u8) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: f32::from(a) / 255.0,
    }
}

// Undocumented Windows Acrylic blur-behind API (same as C# FlyoutWindow.xaml.cs)
#[repr(C)]
struct AccentPolicy {
    accent_state: i32,
    accent_flags: i32,
    gradient_color: u32,
    animation_id: i32,
}

#[repr(C)]
struct WindowCompositionAttributeData {
    attribute: i32,
    data: *mut c_void,
    size_of_data: usize,
}

fn apply_acrylic(hwnd: HWND, gradient_color: u32) {
    type SetWcaFn = unsafe extern "system" fn(HWND, *mut WindowCompositionAttributeData) -> i32;
    let mut policy = AccentPolicy {
        accent_state: 4, // ACCENT_ENABLE_ACRYLICBLURBEHIND
        accent_flags: 0,
        gradient_color,
        animation_id: 0,
    };
    let mut data = WindowCompositionAttributeData {
        attribute: 19, // WCA_ACCENT_POLICY
        data: (&mut policy as *mut AccentPolicy).cast(),
        size_of_data: size_of::<AccentPolicy>(),
    };
    unsafe {
        if let Ok(user32) = GetModuleHandleW(w!("user32.dll")) {
            if let Some(proc_addr) = windows::Win32::System::LibraryLoader::GetProcAddress(
                user32,
                windows_core::s!("SetWindowCompositionAttribute"),
            ) {
                let func: SetWcaFn = std::mem::transmute(proc_addr);
                let _ = func(hwnd, &mut data);
            }
        }
    }
}

pub struct FlyoutWindow {
    hwnd: HWND,
    owner_hwnd: HWND,
    action_msg: u32,
    renderer: Renderer,
    dib: Option<DibBuffer>,
    scale: f32,
    state: FlyoutState,
    hits: LayoutHits,
    dragging_slider: bool,
    last_hide: Option<Instant>,
}

impl FlyoutWindow {
    pub fn create(owner_hwnd: HWND, action_msg: u32) -> Result<Box<Self>, String> {
        let renderer = Renderer::new()?;
        let class_name = w!("CmfTrayFlyoutClass");

        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(flyout_wndproc),
                hInstance: hinst,
                lpszClassName: class_name,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class_name,
                w!("CMF Tray"),
                WS_POPUP,
                0,
                0,
                FLYOUT_DIP_W as i32,
                FLYOUT_DIP_H as i32,
                None,
                None,
                Some(hinst),
                None,
            )
            .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

            let round: i32 = 2; // DWMWCP_ROUND
            let _ = DwmSetWindowAttribute(
                hwnd,
                windows::Win32::Graphics::Dwm::DWMWA_WINDOW_CORNER_PREFERENCE,
                (&round as *const i32).cast(),
                size_of::<i32>() as u32,
            );

            let state = FlyoutState::default();
            apply_acrylic(hwnd, state.theme.acrylic_gradient);

            let boxed = Box::new(Self {
                hwnd,
                owner_hwnd,
                action_msg,
                renderer,
                dib: None,
                scale: 1.0,
                state,
                hits: LayoutHits::default(),
                dragging_slider: false,
                last_hide: None,
            });
            let ptr = Box::into_raw(boxed);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            Ok(Box::from_raw(ptr))
        }
    }

    pub fn state_mut(&mut self) -> &mut FlyoutState {
        &mut self.state
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.state.theme = theme;
        apply_acrylic(self.hwnd, theme.acrylic_gradient);
        self.redraw();
    }

    pub fn redraw(&mut self) {
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    pub fn toggle_at_tray(&mut self, theme: Theme) {
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                return;
            }
        }
        if let Some(t) = self.last_hide {
            if t.elapsed().as_millis() < 250 {
                return;
            }
        }
        self.show_at_tray(theme);
    }

    pub fn show_at_tray(&mut self, theme: Theme) {
        self.set_theme(theme);
        self.position_above_tray();
        self.render_dib();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            let _ = PostMessageW(
                Some(self.owner_hwnd),
                self.action_msg,
                WPARAM(ACTION_FLYOUT_SHOWN),
                LPARAM(0),
            );
        }
    }

    fn position_above_tray(&mut self) {
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);

            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(hmon, &mut mi);

            let mut dpi_x: u32 = 96;
            let mut dpi_y: u32 = 96;
            if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_err()
                || dpi_x == 0
            {
                dpi_x = 96;
            }
            let scale = dpi_x as f32 / 96.0;
            self.scale = scale;

            let pixel_w = (FLYOUT_DIP_W * scale).round() as i32;
            let pixel_h = (FLYOUT_DIP_H * scale).round() as i32;
            let margin = (12.0 * scale).round() as i32;

            let wa = mi.rcWork;
            let mb = mi.rcMonitor;

            let mut pos_x = wa.right - pixel_w - margin;
            let mut pos_y = wa.bottom - pixel_h - margin;
            if wa.top > mb.top {
                pos_y = wa.top + margin;
            }
            if wa.left > mb.left {
                pos_x = wa.left + margin;
            }

            if self
                .dib
                .as_ref()
                .is_none_or(|d| d.w != pixel_w || d.h != pixel_h)
            {
                self.dib = DibBuffer::new(pixel_w, pixel_h).ok();
            }

            let _ = SetWindowPos(
                self.hwnd,
                None,
                pos_x,
                pos_y,
                pixel_w,
                pixel_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn render_dib(&mut self) {
        let Some(ref dib) = self.dib else {
            return;
        };
        self.hits = self.renderer.draw_into(dib, self.scale, &self.state);
    }

    fn post_action(&self, action: usize) {
        unsafe {
            let _ = PostMessageW(
                Some(self.owner_hwnd),
                self.action_msg,
                WPARAM(action),
                LPARAM(0),
            );
        }
    }

    fn slider_level_at(&self, dip_x: f32) -> u8 {
        let s = self.hits.bass_slider;
        let frac = ((dip_x - s.l) / (s.r - s.l).max(1.0)).clamp(0.0, 1.0);
        (frac * f32::from(MAX_BASS_LEVEL))
            .round()
            .clamp(0.0, f32::from(MAX_BASS_LEVEL)) as u8
    }

    fn handle_message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => {
                self.render_dib();
                unsafe {
                    let mut ps = PAINTSTRUCT::default();
                    let hdc = BeginPaint(self.hwnd, &mut ps);
                    if let Some(ref dib) = self.dib {
                        let _ = BitBlt(hdc, 0, 0, dib.w, dib.h, Some(dib.dc), 0, 0, SRCCOPY);
                    }
                    let _ = EndPaint(self.hwnd, &ps);
                }
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == WA_INACTIVE as usize {
                    self.dragging_slider = false;
                    self.last_hide = Some(Instant::now());
                    unsafe {
                        let _ = ShowWindow(self.hwnd, SW_HIDE);
                    }
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                if wparam.0 == VK_ESCAPE.0 as usize {
                    self.last_hide = Some(Instant::now());
                    unsafe {
                        let _ = ShowWindow(self.hwnd, SW_HIDE);
                    }
                }
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                let dip = self.cursor_dip();
                let cursor_id = if let Some((x, y)) = dip {
                    if self.hits.is_interactive(x, y) {
                        IDC_HAND
                    } else {
                        IDC_ARROW
                    }
                } else {
                    IDC_ARROW
                };
                unsafe {
                    let _ = SetCursor(LoadCursorW(None, cursor_id).ok());
                }
                Some(LRESULT(1))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = self.lparam_dip(lparam);
                if self.hits.audio_switch.contains(x, y) {
                    self.post_action(ACTION_AUDIO_SWITCH);
                } else if self.hits.seg_noise.contains(x, y) {
                    self.post_action(ACTION_ANC_HIGH);
                } else if self.hits.seg_trans.contains(x, y) {
                    self.post_action(ACTION_ANC_TRANS);
                } else if self.hits.seg_off.contains(x, y) {
                    self.post_action(ACTION_ANC_OFF);
                } else if self.hits.bass_toggle.contains(x, y) {
                    self.state.bass_on = !self.state.bass_on;
                    self.redraw();
                    self.post_action(ACTION_BASS_TOGGLE);
                } else if self.hits.bass_slider.contains(x, y) {
                    let lvl = self.slider_level_at(x);
                    self.state.bass_level = lvl;
                    self.dragging_slider = true;
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.redraw();
                    self.post_action(ACTION_BASS_LEVEL_BASE + usize::from(lvl));
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                if self.dragging_slider {
                    let (x, _) = self.lparam_dip(lparam);
                    let lvl = self.slider_level_at(x);
                    if lvl != self.state.bass_level {
                        self.state.bass_level = lvl;
                        self.redraw();
                        self.post_action(ACTION_BASS_LEVEL_BASE + usize::from(lvl));
                    }
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                if self.dragging_slider {
                    self.dragging_slider = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    }

    fn lparam_dip(&self, lparam: LPARAM) -> (f32, f32) {
        let px = (lparam.0 & 0xFFFF) as i16 as f32;
        let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
        let s = self.scale.max(0.5);
        (px / s, py / s)
    }

    fn cursor_dip(&self) -> Option<(f32, f32)> {
        unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_err() {
                return None;
            }
            let mut rc = RECT::default();
            if windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut rc).is_err() {
                return None;
            }
            let s = self.scale.max(0.5);
            Some(((pt.x - rc.left) as f32 / s, (pt.y - rc.top) as f32 / s))
        }
    }
}

impl Drop for FlyoutWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_invalid() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe extern "system" fn flyout_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FlyoutWindow };
    if !ptr.is_null() {
        let win = unsafe { &mut *ptr };
        if let Some(res) = win.handle_message(msg, wparam, lparam) {
            return res;
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Renders a sample flyout frame into a PNG file for visual verification.
pub fn render_preview_png(out_path: &str) -> Result<(), String> {
    let renderer = Renderer::new()?;
    let scale = 1.5f32;
    let w = (FLYOUT_DIP_W * scale).round() as i32;
    let h = (FLYOUT_DIP_H * scale).round() as i32;
    let dib = DibBuffer::new(w, h)?;

    let mut theme_cache = crate::theme::ThemeCache::default();
    let state = FlyoutState {
        device_name: "CMF Buds Pro 2".to_string(),
        status: "Подключено".to_string(),
        battery: BatteryState {
            left_pct: Some(85),
            right_pct: Some(90),
            case_pct: Some(60),
            left_charging: false,
            right_charging: true,
            case_charging: false,
        },
        anc: Some(AncMode::AncHigh),
        bass_on: true,
        bass_level: 3,
        phone_audio: false,
        theme: theme_cache.extract(),
    };
    let _ = renderer.draw_into(&dib, scale, &state);

    // Save 32-bit BGRA DIB to PNG via WIC
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory: {e}"))?;
        let stream = factory
            .CreateStream()
            .map_err(|e| format!("WIC CreateStream: {e}"))?;
        stream
            .InitializeFromFilename(&HSTRING::from(out_path), windows::Win32::Foundation::GENERIC_WRITE.0)
            .map_err(|e| format!("WIC InitializeFromFilename: {e}"))?;

        let encoder = factory
            .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())
            .map_err(|e| format!("WIC CreateEncoder: {e}"))?;
        encoder
            .Initialize(&stream, WICBitmapEncoderNoCache)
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
            .SetSize(w as u32, h as u32)
            .map_err(|e| format!("WIC SetSize: {e}"))?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        frame
            .SetPixelFormat(&mut fmt)
            .map_err(|e| format!("WIC SetPixelFormat: {e}"))?;

        let stride = (w * 4) as u32;
        let len = (stride * h as u32) as usize;
        let slice = std::slice::from_raw_parts(dib.bits, len);
        frame
            .WritePixels(h as u32, stride, slice)
            .map_err(|e| format!("WIC WritePixels: {e}"))?;
        frame
            .Commit()
            .map_err(|e| format!("WIC frame Commit: {e}"))?;
        encoder
            .Commit()
            .map_err(|e| format!("WIC encoder Commit: {e}"))?;
    }
    Ok(())
}
