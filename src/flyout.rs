//! Compact native Win32 + Direct2D (software) Flyout Window (344x256 DIP)
//! on a 4px grid with Acrylic blur, WCAG-verified wallpaper theme, vector charging bolt,
//! tabular DirectWrite figures, pixel-art cat sprites, hover/keyboard focus states,
//! and PerMonitorV2 multi-monitor positioning.

use std::ffi::c_void;
use std::mem::size_of;
use std::time::Instant;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_END_CLOSED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_CAP_STYLE_ROUND,
    D2D1_DASH_STYLE_CUSTOM, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1PathGeometry,
    ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_REGULAR, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteTextFormat, IDWriteTypography,
};
use windows::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint, GetMonitorInfoW,
    HBITMAP, HDC, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, PAINTSTRUCT, SRCCOPY, SelectObject,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    SETPROCESSWORKINGSETSIZEEX_FLAGS, SetProcessWorkingSetSizeEx,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW,
    GetWindowRect, GWLP_USERDATA, IDC_ARROW, IDC_HAND, IsWindowVisible, LoadCursorW, PostMessageW,
    RegisterClassW, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SetCursor,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_PAINT, WM_SETCURSOR, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::{s, w};
use windows_numerics::Vector2;

use crate::protocol::{AncMode, BatteryState, MAX_BASS_LEVEL};
use crate::sprites;
use crate::theme::Theme;

const WM_MOUSELEAVE_CODE: u32 = 0x02A3;

// 4px grid dimensions: 344 x 288 DIP, pad 12 -> inner width 320 DIP
pub const FLYOUT_DIP_W: f32 = 344.0;
pub const FLYOUT_DIP_H: f32 = 288.0;

// Custom actions sent back to the main tray window
pub const ACTION_AUDIO_SWITCH: usize = 1;
pub const ACTION_ANC_HIGH: usize = 2;
pub const ACTION_ANC_TRANS: usize = 3;
pub const ACTION_ANC_OFF: usize = 4;
pub const ACTION_BASS_TOGGLE: usize = 5;
pub const ACTION_RECONNECT: usize = 6;
pub const ACTION_LATENCY_TOGGLE: usize = 7;
pub const ACTION_BASS_LEVEL_BASE: usize = 10; // 10..=15
pub const ACTION_FLYOUT_SHOWN: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FocusTarget {
    Reconnect,
    AudioSwitch,
    AncNoise,
    AncTrans,
    AncOff,
    BassToggle,
    BassSlider,
    LatencyToggle,
}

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

    fn to_d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.l,
            top: self.t,
            right: self.r,
            bottom: self.b,
        }
    }

    fn is_valid(self) -> bool {
        self.r > self.l && self.b > self.t
    }

    fn contains(self, x: f32, y: f32) -> bool {
        self.is_valid() && x >= self.l && x <= self.r && y >= self.t && y <= self.b
    }
}

#[derive(Default)]
struct LayoutHits {
    reconnect: HitRect,
    audio_switch: HitRect,
    seg_noise: HitRect,
    seg_trans: HitRect,
    seg_off: HitRect,
    bass_toggle: HitRect,
    bass_slider: HitRect,
    latency_toggle: HitRect,
}

impl LayoutHits {
    fn target_at(&self, x: f32, y: f32, connected: bool) -> Option<FocusTarget> {
        if !connected && self.reconnect.contains(x, y) {
            return Some(FocusTarget::Reconnect);
        }
        if self.audio_switch.contains(x, y) {
            return Some(FocusTarget::AudioSwitch);
        }
        if connected {
            if self.seg_noise.contains(x, y) {
                return Some(FocusTarget::AncNoise);
            }
            if self.seg_trans.contains(x, y) {
                return Some(FocusTarget::AncTrans);
            }
            if self.seg_off.contains(x, y) {
                return Some(FocusTarget::AncOff);
            }
            if self.bass_toggle.contains(x, y) {
                return Some(FocusTarget::BassToggle);
            }
            if self.bass_slider.contains(x, y) {
                return Some(FocusTarget::BassSlider);
            }
            if self.latency_toggle.contains(x, y) {
                return Some(FocusTarget::LatencyToggle);
            }
        }
        None
    }

    fn rect_for(&self, target: FocusTarget) -> Option<(HitRect, f32)> {
        let (hr, rad) = match target {
            FocusTarget::Reconnect => (self.reconnect, 6.0),
            FocusTarget::AudioSwitch => (self.audio_switch, 10.0),
            FocusTarget::AncNoise => (self.seg_noise, 12.0),
            FocusTarget::AncTrans => (self.seg_trans, 12.0),
            FocusTarget::AncOff => (self.seg_off, 12.0),
            FocusTarget::BassToggle => (self.bass_toggle, 10.0),
            FocusTarget::BassSlider => (self.bass_slider, 14.0),
            FocusTarget::LatencyToggle => (self.latency_toggle, 10.0),
        };
        if hr.is_valid() { Some((hr, rad)) } else { None }
    }
}

#[derive(Clone)]
pub struct FlyoutState {
    pub connected: bool,
    pub device_name: String,
    pub status: String,
    pub battery: BatteryState,
    pub anc: Option<AncMode>,
    pub bass_on: bool,
    pub bass_level: u8,
    pub low_lag: Option<bool>,
    pub phone_audio: bool,
    pub theme: Theme,
}

impl Default for FlyoutState {
    fn default() -> Self {
        Self {
            connected: false,
            device_name: "CMF Buds".to_string(),
            status: "Отключено".to_string(),
            battery: BatteryState::default(),
            anc: None,
            bass_on: false,
            bass_level: 0,
            low_lag: None,
            phone_audio: false,
            theme: Theme::default(),
        }
    }
}

pub struct DibBuffer {
    pub dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    pub bits: *mut u8,
    pub w: i32,
    pub h: i32,
}

impl DibBuffer {
    pub fn new(w: i32, h: i32) -> Result<Self, String> {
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
    tabular_typo: IDWriteTypography,
    bmp_cat_pc: ID2D1Bitmap,
    bmp_cat_phone: ID2D1Bitmap,
    // 3-step typography scale: 15.0 (title), 12.0 (section/body/button), 10.5 (meta)
    fmt_name: IDWriteTextFormat,
    fmt_body_med: IDWriteTextFormat,
    fmt_body_reg: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
    fmt_meta_reg: IDWriteTextFormat,
    fmt_meta_med: IDWriteTextFormat,
    fmt_meta_right: IDWriteTextFormat,
    fmt_meta_center_reg: IDWriteTextFormat,
    fmt_meta_center_med: IDWriteTextFormat,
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

            let tabular_typo = dwrite
                .CreateTypography()
                .map_err(|e| format!("CreateTypography: {e}"))?;
            let _ = tabular_typo.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            });

            let bmp_cat_pc = sprites::create_d2d_bitmap(&rt, &sprites::cat_pc())?;
            let bmp_cat_phone = sprites::create_d2d_bitmap(&rt, &sprites::cat_phone())?;

            let make_fmt = |size_dip: f32, weight, halign| -> Result<IDWriteTextFormat, String> {
                let f = dwrite
                    .CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size_dip,
                        w!("ru-RU"),
                    )
                    .map_err(|e| format!("CreateTextFormat: {e}"))?;
                let _ = f.SetTextAlignment(halign);
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                Ok(f)
            };

            Ok(Self {
                fmt_name: make_fmt(15.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                fmt_body_med: make_fmt(
                    12.0,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                )?,
                fmt_body_reg: make_fmt(
                    12.0,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                )?,
                fmt_btn: make_fmt(12.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                fmt_meta_reg: make_fmt(
                    10.5,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                )?,
                fmt_meta_med: make_fmt(
                    10.5,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                )?,
                fmt_meta_right: make_fmt(
                    10.5,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                )?,
                fmt_meta_center_reg: make_fmt(
                    10.5,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                )?,
                fmt_meta_center_med: make_fmt(
                    10.5,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                )?,
                d2d,
                dwrite,
                rt,
                dash_style,
                tabular_typo,
                bmp_cat_pc,
                bmp_cat_phone,
            })
        }
    }

    fn measure_text_width(&self, text: &str, fmt: &IDWriteTextFormat) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&wide, fmt, 320.0, 40.0) else {
                return wide.len() as f32 * 6.0;
            };
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                metrics.widthIncludingTrailingWhitespace
            } else {
                wide.len() as f32 * 6.0
            }
        }
    }

    fn measure_text_width_tabular(&self, text: &str, fmt: &IDWriteTextFormat) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&wide, fmt, 320.0, 40.0) else {
                return wide.len() as f32 * 6.0;
            };
            let range = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: wide.len() as u32,
            };
            let _ = layout.SetTypography(&self.tabular_typo, range);
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                metrics.widthIncludingTrailingWhitespace
            } else {
                wide.len() as f32 * 6.0
            }
        }
    }

    unsafe fn draw_text_tabular(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: &D2D_RECT_F,
        brush: &ID2D1SolidColorBrush,
    ) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let w = (rect.right - rect.left).max(1.0);
        let h = (rect.bottom - rect.top).max(1.0);
        unsafe {
            if let Ok(layout) = self.dwrite.CreateTextLayout(&wide, fmt, w, h) {
                let range = DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: wide.len() as u32,
                };
                let _ = layout.SetTypography(&self.tabular_typo, range);
                self.rt.DrawTextLayout(
                    Vector2 {
                        X: rect.left,
                        Y: rect.top,
                    },
                    &layout,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
    }

    unsafe fn draw_charging_bolt(&self, x: f32, y: f32, brush: &ID2D1SolidColorBrush) {
        // Crisp 6x9 DIP lightning bolt vector geometry (replaces color emoji)
        unsafe {
            let Ok(geo): Result<ID2D1PathGeometry, _> = self.d2d.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geo.Open() else {
                return;
            };
            sink.BeginFigure(
                Vector2 {
                    X: x + 3.6,
                    Y: y + 0.0,
                },
                D2D1_FIGURE_BEGIN_FILLED,
            );
            sink.AddLine(Vector2 {
                X: x + 0.2,
                Y: y + 5.0,
            });
            sink.AddLine(Vector2 {
                X: x + 2.8,
                Y: y + 5.0,
            });
            sink.AddLine(Vector2 {
                X: x + 2.2,
                Y: y + 9.0,
            });
            sink.AddLine(Vector2 {
                X: x + 5.8,
                Y: y + 3.9,
            });
            sink.AddLine(Vector2 {
                X: x + 3.2,
                Y: y + 3.9,
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                self.rt.FillGeometry(&geo, brush, None);
            }
        }
    }

    fn draw_into(
        &self,
        dib: &DibBuffer,
        scale: f32,
        state: &FlyoutState,
        hover: Option<FocusTarget>,
        focus: Option<FocusTarget>,
    ) -> LayoutHits {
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
            let pad = 12.0;

            let c_accent = rgb_f(state.theme.accent);
            let c_contrast = rgb_f(state.theme.contrast);
            let c_card = rgba_f(
                state.theme.card_bg[0],
                state.theme.card_bg[1],
                state.theme.card_bg[2],
                state.theme.card_bg[3],
            );

            let Some(b_white) = brush(rgba_f(255, 255, 255, 255)) else {
                let _ = self.rt.EndDraw(None, None);
                return hits;
            };
            let b_white70 = brush(rgba_f(255, 255, 255, 0xB3)).unwrap_or_else(|| b_white.clone());
            let b_muted = brush(rgba_f(255, 255, 255, 0x70)).unwrap_or_else(|| b_white.clone());
            let b_dim = brush(rgba_f(255, 255, 255, 0x59)).unwrap_or_else(|| b_white.clone());
            let b_border = brush(rgba_f(255, 255, 255, 0x1A)).unwrap_or_else(|| b_white.clone());
            let b_hairline = brush(rgba_f(255, 255, 255, 0x14)).unwrap_or_else(|| b_white.clone());
            let b_focus = brush(rgba_f(255, 255, 255, 0xCC)).unwrap_or_else(|| b_white.clone());
            let b_inset = brush(rgba_f(0, 0, 0, 0x55)).unwrap_or_else(|| b_white.clone());
            let b_inset_dim = brush(rgba_f(0, 0, 0, 0x33)).unwrap_or_else(|| b_white.clone());
            let b_hover_soft = brush(rgba_f(255, 255, 255, 0x0C)).unwrap_or_else(|| b_white.clone());
            let b_hover_pill = brush(rgba_f(255, 255, 255, 0x16)).unwrap_or_else(|| b_white.clone());
            let b_btn_idle = brush(rgba_f(255, 255, 255, 0x16)).unwrap_or_else(|| b_white.clone());
            let b_btn_hover = brush(rgba_f(255, 255, 255, 0x24)).unwrap_or_else(|| b_white.clone());
            let b_bat_track = brush(rgba_f(255, 255, 255, 0x24)).unwrap_or_else(|| b_white.clone());
            let b_low_bat = brush(rgba_f(0xE0, 0x52, 0x52, 0xFF)).unwrap_or_else(|| b_white.clone());
            let b_accent = brush(c_accent).unwrap_or_else(|| b_white.clone());
            let b_contrast = brush(c_contrast).unwrap_or_else(|| b_white.clone());
            let b_card = brush(c_card).unwrap_or_else(|| b_white.clone());
            let b_dot_on_fill = brush(rgba_f(
                state.theme.contrast[0],
                state.theme.contrast[1],
                state.theme.contrast[2],
                0x99,
            ))
            .unwrap_or_else(|| b_contrast.clone());
            let b_dot_idle = brush(rgba_f(255, 255, 255, 0x55)).unwrap_or_else(|| b_white70.clone());
            let b_dot_dim = brush(rgba_f(255, 255, 255, 0x28)).unwrap_or_else(|| b_muted.clone());

            // ===== Outer MainCard (radius 16) =====
            let card_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.5,
                    top: 0.5,
                    right: w - 0.5,
                    bottom: h - 0.5,
                },
                radiusX: 16.0,
                radiusY: 16.0,
            };
            self.rt.FillRoundedRectangle(&card_rr, &b_card);
            self.rt.DrawRoundedRectangle(&card_rr, &b_border, 1.0, None);

            let inner_l = pad; // 12
            let inner_r = w - pad; // 332
            let inner_w = inner_r - inner_l; // 320

            // ===== Row 0: Header (y = 12..48, height 36) =====
            let row0_top = 12.0;
            let right_reserve = if state.connected {
                // Pre-measure tight L, R, Кейс battery columns
                let pair_gap = 4.0;
                let bolt_w = 6.0;
                let bolt_gap = 2.0;
                let col_gap = 8.0;
                let raw_bats = [
                    ("L", state.battery.left_pct, state.battery.left_charging, 36.0),
                    ("R", state.battery.right_pct, state.battery.right_charging, 36.0),
                    ("Кейс", state.battery.case_pct, state.battery.case_charging, 42.0),
                ];
                let mut metrics = Vec::with_capacity(3);
                let mut total_w = 0.0f32;
                for (i, (label, pct, charging, min_w)) in raw_bats.iter().enumerate() {
                    let pct_text = match pct {
                        Some(v) => format!("{v}%"),
                        None => "—".to_string(),
                    };
                    let lbl_w = self.measure_text_width(label, &self.fmt_meta_reg);
                    let pct_w = self.measure_text_width_tabular(&pct_text, &self.fmt_meta_med);
                    let mid_w = if *charging {
                        bolt_gap + bolt_w + bolt_gap
                    } else {
                        pair_gap
                    };
                    let col_w = (lbl_w + mid_w + pct_w).max(*min_w);
                    total_w += col_w + if i < 2 { col_gap } else { 0.0 };
                    metrics.push((*label, pct_text, lbl_w, mid_w, pct_w, col_w, *pct, *charging));
                }

                let mut cur_x = inner_r - total_w;
                let bat_y = row0_top + 6.0;
                for (label, pct_text, lbl_w, mid_w, pct_w, col_w, pct, charging) in metrics {
                    let content_w = lbl_w + mid_w + pct_w;
                    let tx = cur_x + (col_w - content_w) * 0.5;
                    let lbl_rc = D2D_RECT_F {
                        left: tx,
                        top: bat_y,
                        right: tx + lbl_w + 2.0,
                        bottom: bat_y + 14.0,
                    };
                    self.draw_text(label, &self.fmt_meta_reg, &lbl_rc, &b_white70);

                    if charging {
                        self.draw_charging_bolt(tx + lbl_w + bolt_gap, bat_y + 2.5, &b_accent);
                    }

                    let pct_rc = D2D_RECT_F {
                        left: tx + lbl_w + mid_w,
                        top: bat_y,
                        right: tx + lbl_w + mid_w + pct_w + 2.0,
                        bottom: bat_y + 14.0,
                    };
                    let is_low = pct.is_some_and(|v| v <= 20) && !charging;
                    self.draw_text_tabular(
                        &pct_text,
                        &self.fmt_meta_med,
                        &pct_rc,
                        if is_low { &b_low_bat } else { &b_white },
                    );

                    let bar_y = bat_y + 18.0;
                    let bar_h = 4.0;
                    let track_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cur_x,
                            top: bar_y,
                            right: cur_x + col_w,
                            bottom: bar_y + bar_h,
                        },
                        radiusX: 2.0,
                        radiusY: 2.0,
                    };
                    self.rt.FillRoundedRectangle(&track_rr, &b_bat_track);

                    if let Some(v) = pct {
                        let frac = (f32::from(v) / 100.0).clamp(0.0, 1.0);
                        let fill_w = (col_w * frac).max(if v > 0 { bar_h } else { 0.0 });
                        if fill_w > 0.1 {
                            let fill_rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cur_x,
                                    top: bar_y,
                                    right: cur_x + fill_w,
                                    bottom: bar_y + bar_h,
                                },
                                radiusX: 2.0,
                                radiusY: 2.0,
                            };
                            self.rt
                                .FillRoundedRectangle(&fill_rr, if is_low { &b_low_bat } else { &b_accent });
                        }
                    }
                    cur_x += col_w + col_gap;
                }
                total_w + 12.0
            } else {
                // Actionable disconnected empty state button
                let btn_text = "Подключить";
                let btn_w = (self.measure_text_width(btn_text, &self.fmt_btn) + 20.0).max(96.0);
                let btn_h = 24.0;
                let btn_rc = D2D_RECT_F {
                    left: inner_r - btn_w,
                    top: row0_top + 6.0,
                    right: inner_r,
                    bottom: row0_top + 6.0 + btn_h,
                };
                hits.reconnect = HitRect::from_d2d(btn_rc);
                let btn_rr = D2D1_ROUNDED_RECT {
                    rect: btn_rc,
                    radiusX: 6.0,
                    radiusY: 6.0,
                };
                let is_hover = hover == Some(FocusTarget::Reconnect);
                self.rt
                    .FillRoundedRectangle(&btn_rr, if is_hover { &b_btn_hover } else { &b_btn_idle });
                self.rt.DrawRoundedRectangle(&btn_rr, &b_hairline, 1.0, None);
                self.draw_text(btn_text, &self.fmt_btn, &btn_rc, &b_white);
                btn_w + 12.0
            };

            let name_rc = D2D_RECT_F {
                left: inner_l,
                top: row0_top,
                right: inner_r - right_reserve,
                bottom: row0_top + 20.0,
            };
            self.draw_text(&state.device_name, &self.fmt_name, &name_rc, &b_white);

            let status_rc = D2D_RECT_F {
                left: inner_l,
                top: row0_top + 20.0,
                right: inner_r - right_reserve,
                bottom: row0_top + 36.0,
            };
            self.draw_text(
                &state.status,
                &self.fmt_meta_reg,
                &status_rc,
                if state.connected { &b_white70 } else { &b_muted },
            );

            // ===== Row 1: Audio Source Switch (y = 60..96, height 36, radius 10) =====
            let row1_top = 60.0;
            let row1_h = 36.0;
            let audio_rc = D2D_RECT_F {
                left: inner_l,
                top: row1_top,
                right: inner_r,
                bottom: row1_top + row1_h,
            };
            let audio_rr = D2D1_ROUNDED_RECT {
                rect: audio_rc,
                radiusX: 10.0,
                radiusY: 10.0,
            };
            hits.audio_switch = HitRect::from_d2d(audio_rc);
            let audio_hover = hover == Some(FocusTarget::AudioSwitch);
            self.rt.FillRoundedRectangle(&audio_rr, &b_inset);
            if audio_hover {
                self.rt.FillRoundedRectangle(&audio_rr, &b_hover_soft);
            }
            self.rt.DrawRoundedRectangle(&audio_rr, &b_hairline, 1.0, None);

            let lbl_text = "Источник звука";
            let lbl_w = self.measure_text_width(lbl_text, &self.fmt_body_reg);
            let lbl_audio_rc = D2D_RECT_F {
                left: inner_l + 10.0,
                top: row1_top,
                right: inner_l + 10.0 + lbl_w + 4.0,
                bottom: row1_top + row1_h,
            };
            self.draw_text(lbl_text, &self.fmt_body_reg, &lbl_audio_rc, &b_white70);

            // Pixel-art cat sprite (20x16 -> 25x20 DIP, nearest-neighbor)
            let cat_w = 25.0;
            let cat_h = 20.0;
            let cat_x = (inner_l + 10.0 + lbl_w + 8.0).round();
            let cat_y = (row1_top + (row1_h - cat_h) * 0.5).round();
            let cat_rc = sprites::rect_at(cat_x, cat_y, cat_w, cat_h);
            let bmp = if state.phone_audio {
                &self.bmp_cat_phone
            } else {
                &self.bmp_cat_pc
            };
            self.rt.DrawBitmap(
                bmp,
                Some(&cat_rc),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                None,
            );

            // Single accent button when phone audio is active; quiet elevated button otherwise
            let btn_text = if state.phone_audio {
                "Вернуть на ПК"
            } else {
                "Отдать телефону"
            };
            let btn_w = (self.measure_text_width(btn_text, &self.fmt_btn) + 18.0).max(108.0);
            let btn_h = 24.0;
            let btn_rc = D2D_RECT_F {
                left: inner_r - 6.0 - btn_w,
                top: row1_top + 6.0,
                right: inner_r - 6.0,
                bottom: row1_top + 6.0 + btn_h,
            };
            let btn_rr = D2D1_ROUNDED_RECT {
                rect: btn_rc,
                radiusX: 6.0,
                radiusY: 6.0,
            };
            if state.phone_audio {
                self.rt.FillRoundedRectangle(&btn_rr, &b_accent);
                if audio_hover {
                    self.rt.FillRoundedRectangle(&btn_rr, &b_hover_soft);
                }
                self.draw_text(btn_text, &self.fmt_btn, &btn_rc, &b_contrast);
            } else {
                self.rt.FillRoundedRectangle(
                    &btn_rr,
                    if audio_hover { &b_btn_hover } else { &b_btn_idle },
                );
                self.draw_text(btn_text, &self.fmt_btn, &btn_rc, &b_white);
            }

            // ===== Row 2: Noise Control (y = 108..178) =====
            let row2_top = 108.0;
            let nc_title_rc = D2D_RECT_F {
                left: inner_l,
                top: row2_top,
                right: inner_r,
                bottom: row2_top + 16.0,
            };
            self.draw_text(
                "Управление шумом",
                &self.fmt_body_med,
                &nc_title_rc,
                if state.connected { &b_white } else { &b_dim },
            );

            let seg_top = 132.0;
            let seg_h = 28.0;
            let seg_track_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: inner_l,
                    top: seg_top,
                    right: inner_r,
                    bottom: seg_top + seg_h,
                },
                radiusX: 14.0,
                radiusY: 14.0,
            };
            self.rt.FillRoundedRectangle(
                &seg_track_rr,
                if state.connected { &b_inset } else { &b_inset_dim },
            );

            let seg_pad = 2.0;
            let seg_w = (inner_w - seg_pad * 2.0) / 3.0;
            let nc_on = state.connected && state.anc.is_some_and(AncMode::is_anc_on);
            let tr_on = state.connected && state.anc == Some(AncMode::Transparency);
            let off_on = state.connected && state.anc == Some(AncMode::Off);

            let seg_defs = [
                (0, FocusTarget::AncNoise, nc_on, "Шумоподавление"),
                (1, FocusTarget::AncTrans, tr_on, "Прозрачность"),
                (2, FocusTarget::AncOff, off_on, "Выкл"),
            ];
            for (idx, target, active, caption) in seg_defs {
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
                let pill = D2D1_ROUNDED_RECT {
                    rect: src,
                    radiusX: 12.0,
                    radiusY: 12.0,
                };
                if active {
                    self.rt.FillRoundedRectangle(&pill, &b_accent);
                } else if state.connected && hover == Some(target) {
                    self.rt.FillRoundedRectangle(&pill, &b_hover_pill);
                }

                let icon_brush = if !state.connected {
                    &b_dim
                } else if active {
                    &b_contrast
                } else {
                    &b_white
                };
                let cx = (src.left + src.right) * 0.5;
                let cy = (src.top + src.bottom) * 0.5;
                let ring = D2D1_ELLIPSE {
                    point: Vector2 { X: cx, Y: cy },
                    radiusX: 6.0,
                    radiusY: 6.0,
                };
                let dot = D2D1_ELLIPSE {
                    point: Vector2 { X: cx, Y: cy },
                    radiusX: 1.6,
                    radiusY: 1.6,
                };
                match idx {
                    0 => {
                        self.rt.DrawEllipse(&ring, icon_brush, 1.4, None);
                        self.rt.FillEllipse(&dot, icon_brush);
                    }
                    1 => {
                        self.rt.DrawEllipse(&ring, icon_brush, 1.5, &self.dash_style);
                        self.rt.FillEllipse(&dot, icon_brush);
                    }
                    _ => {
                        self.rt.DrawEllipse(&ring, icon_brush, 1.4, None);
                        let d = 4.2;
                        self.rt.DrawLine(
                            Vector2 { X: cx - d, Y: cy + d },
                            Vector2 { X: cx + d, Y: cy - d },
                            icon_brush,
                            1.4,
                            None,
                        );
                    }
                }

                let cap_rc = D2D_RECT_F {
                    left: sl,
                    top: 164.0,
                    right: sl + seg_w,
                    bottom: 178.0,
                };
                let (cap_fmt, cap_br) = if !state.connected {
                    (&self.fmt_meta_center_reg, &b_dim)
                } else if active {
                    (&self.fmt_meta_center_med, &b_white)
                } else {
                    (&self.fmt_meta_center_reg, &b_white70)
                };
                self.draw_text(caption, cap_fmt, &cap_rc, cap_br);
            }

            // ===== Row 3: Ultra Bass (y = 190..244) =====
            let row3_top = 190.0;
            let ub_active = state.connected && state.bass_on;
            let level = state.bass_level.min(MAX_BASS_LEVEL);

            let tog_w = 36.0;
            let tog_h = 20.0;
            let tog_rc = D2D_RECT_F {
                left: inner_r - tog_w,
                top: row3_top,
                right: inner_r,
                bottom: row3_top + tog_h,
            };
            hits.bass_toggle = HitRect::from_d2d(tog_rc);

            let ub_title_rc = D2D_RECT_F {
                left: inner_l,
                top: row3_top,
                right: tog_rc.left - 56.0,
                bottom: row3_top + 20.0,
            };
            self.draw_text(
                "Ультра бас",
                &self.fmt_body_med,
                &ub_title_rc,
                if state.connected { &b_white } else { &b_dim },
            );

            // Quiet tabular readout next to toggle
            let readout_text = if !state.connected {
                "—".to_string()
            } else if state.bass_on {
                format!("{level} / {MAX_BASS_LEVEL}")
            } else {
                "Выкл".to_string()
            };
            let readout_rc = D2D_RECT_F {
                left: tog_rc.left - 56.0,
                top: row3_top,
                right: tog_rc.left - 8.0,
                bottom: row3_top + 20.0,
            };
            self.draw_text_tabular(
                &readout_text,
                &self.fmt_meta_right,
                &readout_rc,
                if ub_active { &b_white70 } else { &b_dim },
            );

            let tog_rr = D2D1_ROUNDED_RECT {
                rect: tog_rc,
                radiusX: 10.0,
                radiusY: 10.0,
            };
            self.rt.FillRoundedRectangle(
                &tog_rr,
                if ub_active {
                    &b_accent
                } else if state.connected {
                    &b_inset
                } else {
                    &b_inset_dim
                },
            );
            if state.connected && hover == Some(FocusTarget::BassToggle) {
                self.rt.DrawRoundedRectangle(&tog_rr, &b_white70, 1.0, None);
            } else if !ub_active {
                self.rt.DrawRoundedRectangle(&tog_rr, &b_hairline, 1.0, None);
            }
            let knob_r = 7.0;
            let knob_inset = 3.0;
            let knob_cx = if ub_active {
                tog_rc.right - knob_inset - knob_r
            } else {
                tog_rc.left + knob_inset + knob_r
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
                if !state.connected {
                    &b_dim
                } else if ub_active {
                    &b_contrast
                } else {
                    &b_white
                },
            );

            // Bass slider track (y = 216..244, height 28, radius 14)
            let sld_top = 216.0;
            let sld_h = 28.0;
            let sld_rc = D2D_RECT_F {
                left: inner_l,
                top: sld_top,
                right: inner_r,
                bottom: sld_top + sld_h,
            };
            hits.bass_slider = HitRect::from_d2d(sld_rc);

            let sld_rr = D2D1_ROUNDED_RECT {
                rect: sld_rc,
                radiusX: 14.0,
                radiusY: 14.0,
            };
            self.rt.FillRoundedRectangle(
                &sld_rr,
                if ub_active { &b_inset } else { &b_inset_dim },
            );
            if state.connected && hover == Some(FocusTarget::BassSlider) {
                self.rt.DrawRoundedRectangle(&sld_rr, &b_hairline, 1.0, None);
            }

            if level > 0 && state.connected {
                let inset = 3.0;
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
                    radiusX: 11.0,
                    radiusY: 11.0,
                };
                if ub_active {
                    self.rt.FillRoundedRectangle(&fill_rr, &b_accent);
                } else {
                    let b_fill_dim = brush(D2D1_COLOR_F {
                        r: c_accent.r,
                        g: c_accent.g,
                        b: c_accent.b,
                        a: 0.30,
                    })
                    .unwrap_or_else(|| b_accent.clone());
                    self.rt.FillRoundedRectangle(&fill_rr, &b_fill_dim);
                }
            }

            let step = inner_w / 5.0;
            for i in 0..5 {
                let dx = inner_l + step * (i as f32 + 0.5);
                let dy = sld_top + sld_h * 0.5;
                let dot_br = if ub_active && (i as u8) < level {
                    &b_dot_on_fill
                } else if state.connected {
                    &b_dot_idle
                } else {
                    &b_dot_dim
                };
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 { X: dx, Y: dy },
                        radiusX: 2.0,
                        radiusY: 2.0,
                    },
                    dot_br,
                );
            }

            // ===== Row 4: Low Latency (y = 256..276, 12px gap after slider, 12px bottom pad) =====
            let row4_top = 256.0;
            let lat_active = state.connected && state.low_lag == Some(true);
            let lat_tog_rc = D2D_RECT_F {
                left: inner_r - 36.0,
                top: row4_top,
                right: inner_r,
                bottom: row4_top + 20.0,
            };
            hits.latency_toggle = HitRect::from_d2d(lat_tog_rc);

            let lat_title_rc = D2D_RECT_F {
                left: inner_l,
                top: row4_top,
                right: lat_tog_rc.left - 56.0,
                bottom: row4_top + 20.0,
            };
            self.draw_text(
                "Низкая задержка",
                &self.fmt_body_med,
                &lat_title_rc,
                if state.connected { &b_white } else { &b_dim },
            );

            let (lat_text, lat_text_br) = if !state.connected {
                ("—", &b_dim)
            } else {
                match state.low_lag {
                    Some(true) => ("Вкл", &b_white70),
                    Some(false) => ("Выкл", &b_dim),
                    None => ("—", &b_dim),
                }
            };
            let lat_val_rc = D2D_RECT_F {
                left: lat_tog_rc.left - 56.0,
                top: row4_top,
                right: lat_tog_rc.left - 8.0,
                bottom: row4_top + 20.0,
            };
            self.draw_text(lat_text, &self.fmt_meta_right, &lat_val_rc, lat_text_br);

            let lat_tog_rr = D2D1_ROUNDED_RECT {
                rect: lat_tog_rc,
                radiusX: 10.0,
                radiusY: 10.0,
            };
            self.rt.FillRoundedRectangle(
                &lat_tog_rr,
                if lat_active {
                    &b_accent
                } else if state.connected {
                    &b_inset
                } else {
                    &b_inset_dim
                },
            );
            if state.connected && hover == Some(FocusTarget::LatencyToggle) {
                self.rt.DrawRoundedRectangle(&lat_tog_rr, &b_white70, 1.0, None);
            } else if !lat_active {
                self.rt.DrawRoundedRectangle(&lat_tog_rr, &b_hairline, 1.0, None);
            }
            let lat_knob_cx = if lat_active {
                lat_tog_rc.right - 3.0 - 7.0
            } else {
                lat_tog_rc.left + 3.0 + 7.0
            };
            let lat_knob_cy = (lat_tog_rc.top + lat_tog_rc.bottom) * 0.5;
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2 {
                        X: lat_knob_cx,
                        Y: lat_knob_cy,
                    },
                    radiusX: 7.0,
                    radiusY: 7.0,
                },
                if !state.connected {
                    &b_dim
                } else if lat_active {
                    &b_contrast
                } else {
                    &b_white
                },
            );

            // ===== Keyboard focus ring =====
            if let Some(ft) = focus {
                if let Some((hr, rad)) = hits.rect_for(ft) {
                    let fr = D2D1_ROUNDED_RECT {
                        rect: hr.to_d2d(),
                        radiusX: rad,
                        radiusY: rad,
                    };
                    self.rt.DrawRoundedRectangle(&fr, &b_focus, 1.5, None);
                }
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
    ) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.rt.DrawText(
                &wide,
                fmt,
                rect,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                Default::default(),
            );
        }
    }
}

pub fn rgb_f(rgb: [u8; 3]) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(rgb[0]) / 255.0,
        g: f32::from(rgb[1]) / 255.0,
        b: f32::from(rgb[2]) / 255.0,
        a: 1.0,
    }
}

pub fn rgba_f(r: u8, g: u8, b: u8, a: u8) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: f32::from(a) / 255.0,
    }
}

// Undocumented Windows Acrylic blur-behind API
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

pub fn apply_acrylic(hwnd: HWND, gradient_color: u32) {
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
            if let Some(proc_addr) = GetProcAddress(user32, s!("SetWindowCompositionAttribute")) {
                let func: SetWcaFn = std::mem::transmute(proc_addr);
                let _ = func(hwnd, &mut data);
            }
        }
    }
}

pub fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSizeEx(
            GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
            SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        );
    }
}

pub struct FlyoutWindow {
    hwnd: HWND,
    owner_hwnd: HWND,
    action_msg: u32,
    renderer: Option<Renderer>,
    dib: Option<DibBuffer>,
    scale: f32,
    state: FlyoutState,
    hits: LayoutHits,
    hover: Option<FocusTarget>,
    focus: Option<FocusTarget>,
    tracking_leave: bool,
    dragging_slider: bool,
    last_hide: Option<Instant>,
}

impl FlyoutWindow {
    pub fn create(owner_hwnd: HWND, action_msg: u32) -> Result<Box<Self>, String> {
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
                renderer: None,
                dib: None,
                scale: 1.0,
                state,
                hits: LayoutHits::default(),
                hover: None,
                focus: None,
                tracking_leave: false,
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

    pub fn hide(&mut self) {
        self.dragging_slider = false;
        self.hover = None;
        self.focus = None;
        self.tracking_leave = false;
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() {
                self.last_hide = Some(Instant::now());
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        // Release software D2D/WARP target and DIB backing buffer while hidden
        self.dib = None;
        self.renderer = None;
        trim_working_set();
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
                self.hide();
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
        self.hover = None;
        self.focus = None;
        self.tracking_leave = false;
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
            let margin = (10.0 * scale).round() as i32;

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
        if self.renderer.is_none() {
            self.renderer = Renderer::new().ok();
        }
        let Some(ref renderer) = self.renderer else {
            return;
        };
        self.hits = renderer.draw_into(dib, self.scale, &self.state, self.hover, self.focus);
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

    fn focus_order(&self) -> &'static [FocusTarget] {
        if self.state.connected {
            &[
                FocusTarget::AudioSwitch,
                FocusTarget::AncNoise,
                FocusTarget::AncTrans,
                FocusTarget::AncOff,
                FocusTarget::BassToggle,
                FocusTarget::BassSlider,
                FocusTarget::LatencyToggle,
            ]
        } else {
            &[FocusTarget::Reconnect, FocusTarget::AudioSwitch]
        }
    }

    fn activate_target(&mut self, target: FocusTarget) {
        match target {
            FocusTarget::Reconnect => self.post_action(ACTION_RECONNECT),
            FocusTarget::AudioSwitch => self.post_action(ACTION_AUDIO_SWITCH),
            FocusTarget::AncNoise if self.state.connected => self.post_action(ACTION_ANC_HIGH),
            FocusTarget::AncTrans if self.state.connected => self.post_action(ACTION_ANC_TRANS),
            FocusTarget::AncOff if self.state.connected => self.post_action(ACTION_ANC_OFF),
            FocusTarget::BassToggle if self.state.connected => {
                self.state.bass_on = !self.state.bass_on;
                self.redraw();
                self.post_action(ACTION_BASS_TOGGLE);
            }
            FocusTarget::BassSlider if self.state.connected => {
                let next = (self.state.bass_level + 1) % (MAX_BASS_LEVEL + 1);
                self.state.bass_level = next;
                self.redraw();
                self.post_action(ACTION_BASS_LEVEL_BASE + usize::from(next));
            }
            FocusTarget::LatencyToggle if self.state.connected => {
                let next = !self.state.low_lag.unwrap_or(false);
                self.state.low_lag = Some(next);
                self.redraw();
                self.post_action(ACTION_LATENCY_TOGGLE);
            }
            _ => {}
        }
    }

    fn handle_message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => {
                if unsafe { IsWindowVisible(self.hwnd).as_bool() } {
                    self.render_dib();
                }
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
                    self.hide();
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_ESCAPE.0 {
                    self.hide();
                } else if vk == VK_TAB.0 {
                    let order = self.focus_order();
                    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
                    let next = match self.focus.and_then(|cur| order.iter().position(|&t| t == cur))
                    {
                        Some(idx) if shift => order[(idx + order.len() - 1) % order.len()],
                        Some(idx) => order[(idx + 1) % order.len()],
                        None if shift => *order.last().unwrap(),
                        None => order[0],
                    };
                    self.focus = Some(next);
                    self.redraw();
                } else if vk == VK_LEFT.0 || vk == VK_RIGHT.0 {
                    let right = vk == VK_RIGHT.0;
                    match self.focus {
                        Some(FocusTarget::AncNoise | FocusTarget::AncTrans | FocusTarget::AncOff)
                            if self.state.connected =>
                        {
                            let anc_order = [
                                FocusTarget::AncNoise,
                                FocusTarget::AncTrans,
                                FocusTarget::AncOff,
                            ];
                            let idx = anc_order
                                .iter()
                                .position(|&t| Some(t) == self.focus)
                                .unwrap_or(0);
                            let next_idx = if right {
                                (idx + 1) % 3
                            } else {
                                (idx + 2) % 3
                            };
                            let target = anc_order[next_idx];
                            self.focus = Some(target);
                            self.activate_target(target);
                            self.redraw();
                        }
                        Some(FocusTarget::BassSlider) if self.state.connected => {
                            let lvl = if right {
                                (self.state.bass_level + 1).min(MAX_BASS_LEVEL)
                            } else {
                                self.state.bass_level.saturating_sub(1)
                            };
                            if lvl != self.state.bass_level {
                                self.state.bass_level = lvl;
                                self.redraw();
                                self.post_action(ACTION_BASS_LEVEL_BASE + usize::from(lvl));
                            }
                        }
                        _ => {}
                    }
                } else if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
                    if let Some(target) = self.focus {
                        self.activate_target(target);
                    }
                }
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                let cursor_id = if self
                    .cursor_dip()
                    .and_then(|(x, y)| self.hits.target_at(x, y, self.state.connected))
                    .is_some()
                {
                    IDC_HAND
                } else {
                    IDC_ARROW
                };
                unsafe {
                    let _ = SetCursor(LoadCursorW(None, cursor_id).ok());
                }
                Some(LRESULT(1))
            }
            WM_LBUTTONDOWN => {
                self.focus = None;
                let (x, y) = self.lparam_dip(lparam);
                if let Some(target) = self.hits.target_at(x, y, self.state.connected) {
                    if target == FocusTarget::BassSlider {
                        let lvl = self.slider_level_at(x);
                        self.state.bass_level = lvl;
                        self.dragging_slider = true;
                        unsafe {
                            SetCapture(self.hwnd);
                        }
                        self.redraw();
                        self.post_action(ACTION_BASS_LEVEL_BASE + usize::from(lvl));
                    } else {
                        self.activate_target(target);
                    }
                } else {
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                if !self.tracking_leave {
                    self.tracking_leave = true;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                }
                let (x, _) = self.lparam_dip(lparam);
                let (_, y) = self.lparam_dip(lparam);
                if self.dragging_slider {
                    let lvl = self.slider_level_at(x);
                    if lvl != self.state.bass_level {
                        self.state.bass_level = lvl;
                        self.redraw();
                        self.post_action(ACTION_BASS_LEVEL_BASE + usize::from(lvl));
                    }
                } else {
                    let new_hover = self.hits.target_at(x, y, self.state.connected);
                    if new_hover != self.hover {
                        self.hover = new_hover;
                        self.redraw();
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE_CODE => {
                self.tracking_leave = false;
                if self.hover.is_some() {
                    self.hover = None;
                    self.redraw();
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
            if GetWindowRect(self.hwnd, &mut rc).is_err() {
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

/// Renders a sample flyout frame into a PNG file for visual QA.
pub fn render_flyout_preview_png(
    out_path: &str,
    phone_audio: bool,
    connected: bool,
) -> Result<(), String> {
    let renderer = Renderer::new()?;
    let scale = 1.5f32;
    let w = (FLYOUT_DIP_W * scale).round() as i32;
    let h = (FLYOUT_DIP_H * scale).round() as i32;
    let dib = DibBuffer::new(w, h)?;

    let mut theme_cache = crate::theme::ThemeCache::default();
    let state = FlyoutState {
        connected,
        device_name: "CMF Buds Pro 2".to_string(),
        status: if connected {
            "Подключено".to_string()
        } else {
            "Отключено".to_string()
        },
        battery: if connected {
            BatteryState {
                left_pct: Some(100),
                right_pct: Some(65),
                case_pct: None,
                left_charging: false,
                right_charging: true,
                case_charging: false,
            }
        } else {
            BatteryState::default()
        },
        anc: if connected {
            Some(if phone_audio {
                AncMode::Transparency
            } else {
                AncMode::AncHigh
            })
        } else {
            None
        },
        bass_on: connected,
        bass_level: if connected { 3 } else { 0 },
        low_lag: if connected { Some(!phone_audio) } else { None },
        phone_audio,
        theme: theme_cache.extract(),
    };
    let _ = renderer.draw_into(&dib, scale, &state, None, None);

    let slice = unsafe { std::slice::from_raw_parts(dib.bits, (w * h * 4) as usize) };
    sprites::write_png_file(out_path, w as u32, h as u32, slice)
}
