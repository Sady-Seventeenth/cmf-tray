//! Custom dark Direct2D + Acrylic modal dialog for manually selecting a paired Bluetooth device.

use std::mem::size_of;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT,
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_REGULAR, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_RANGE,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
    IDWriteTypography,
};
use windows::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_ESCAPE,
    VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetMessageW, GetWindowLongPtrW, GetWindowRect, GWLP_USERDATA, IDC_ARROW, IDC_HAND, LoadCursorW,
    MSG, RegisterClassW, SW_SHOW, SetCursor, SetForegroundWindow, SetWindowLongPtrW,
    ShowWindow, TranslateMessage, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETCURSOR, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::w;
use windows_numerics::Vector2;

use crate::bluetooth::Candidate;
use crate::flyout::{DibBuffer, apply_acrylic, rgb_f, rgba_f};
use crate::sprites;
use crate::theme::Theme;

const WM_MOUSELEAVE_CODE: u32 = 0x02A3;

const PICKER_DIP_W: f32 = 360.0;
const PAD: f32 = 12.0;
const HEADER_H: f32 = 32.0;
const ROW_H: f32 = 44.0;
const ROW_GAP: f32 = 4.0;
const FOOTER_H: f32 = 32.0;
const MAX_VISIBLE_ROWS: usize = 6;

fn picker_dip_h(item_count: usize) -> f32 {
    let vis = item_count.clamp(1, MAX_VISIBLE_ROWS);
    let list_h = vis as f32 * ROW_H + (vis.saturating_sub(1)) as f32 * ROW_GAP;
    PAD + HEADER_H + PAD + list_h + PAD + FOOTER_H + PAD
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickerHover {
    Close,
    Row(usize),
    Cancel,
    Connect,
}

#[derive(Clone, Copy, Default)]
struct RectF {
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

impl RectF {
    fn from_d2d(rc: D2D_RECT_F) -> Self {
        Self {
            l: rc.left,
            t: rc.top,
            r: rc.right,
            b: rc.bottom,
        }
    }

    fn contains(self, x: f32, y: f32) -> bool {
        self.r > self.l && self.b > self.t && x >= self.l && x <= self.r && y >= self.t && y <= self.b
    }
}

#[derive(Default)]
struct PickerHits {
    close: RectF,
    cancel: RectF,
    connect: RectF,
    rows: Vec<(usize, RectF)>,
}

impl PickerHits {
    fn hit_at(&self, x: f32, y: f32) -> Option<PickerHover> {
        if self.close.contains(x, y) {
            return Some(PickerHover::Close);
        }
        if self.connect.contains(x, y) {
            return Some(PickerHover::Connect);
        }
        if self.cancel.contains(x, y) {
            return Some(PickerHover::Cancel);
        }
        for &(idx, rc) in &self.rows {
            if rc.contains(x, y) {
                return Some(PickerHover::Row(idx));
            }
        }
        None
    }
}

struct PickerRenderer {
    _d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    tabular_typo: IDWriteTypography,
    fmt_title: IDWriteTextFormat,
    fmt_name: IDWriteTextFormat,
    fmt_meta: IDWriteTextFormat,
    fmt_meta_right: IDWriteTextFormat,
    fmt_btn: IDWriteTextFormat,
}

impl PickerRenderer {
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

            let tabular_typo = dwrite
                .CreateTypography()
                .map_err(|e| format!("CreateTypography: {e}"))?;
            let _ = tabular_typo.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            });

            let make_fmt = |size: f32, weight, align| -> Result<IDWriteTextFormat, String> {
                let f = dwrite
                    .CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("ru-RU"),
                    )
                    .map_err(|e| format!("CreateTextFormat: {e}"))?;
                let _ = f.SetTextAlignment(align);
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                Ok(f)
            };

            Ok(Self {
                fmt_title: make_fmt(15.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                fmt_name: make_fmt(12.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                fmt_meta: make_fmt(10.5, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                fmt_meta_right: make_fmt(
                    10.5,
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                )?,
                fmt_btn: make_fmt(12.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                _d2d: d2d,
                dwrite,
                rt,
                tabular_typo,
            })
        }
    }

    fn draw_into(
        &self,
        dib: &DibBuffer,
        scale: f32,
        items: &[Candidate],
        selected: usize,
        scroll_top: usize,
        hover: Option<PickerHover>,
        theme: &Theme,
    ) -> PickerHits {
        let mut hits = PickerHits::default();
        let dip_h = picker_dip_h(items.len());
        let vis_rows = items.len().clamp(1, MAX_VISIBLE_ROWS);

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
            let Some(b_white) = brush(rgba_f(255, 255, 255, 255)) else {
                let _ = self.rt.EndDraw(None, None);
                return hits;
            };
            let b_white70 = brush(rgba_f(255, 255, 255, 0xB3)).unwrap_or_else(|| b_white.clone());
            let b_muted = brush(rgba_f(255, 255, 255, 0x70)).unwrap_or_else(|| b_white.clone());
            let b_border = brush(rgba_f(255, 255, 255, 0x1A)).unwrap_or_else(|| b_white.clone());
            let b_inset = brush(rgba_f(0, 0, 0, 0x44)).unwrap_or_else(|| b_white.clone());
            let b_row_sel = brush(rgba_f(255, 255, 255, 0x10)).unwrap_or_else(|| b_white.clone());
            let b_row_hov = brush(rgba_f(255, 255, 255, 0x0C)).unwrap_or_else(|| b_white.clone());
            let b_btn_idle = brush(rgba_f(255, 255, 255, 0x14)).unwrap_or_else(|| b_white.clone());
            let b_btn_hov = brush(rgba_f(255, 255, 255, 0x22)).unwrap_or_else(|| b_white.clone());
            let b_accent = brush(rgb_f(theme.accent)).unwrap_or_else(|| b_white.clone());
            let b_contrast = brush(rgb_f(theme.contrast)).unwrap_or_else(|| b_white.clone());
            let b_card = brush(rgba_f(
                theme.card_bg[0],
                theme.card_bg[1],
                theme.card_bg[2],
                theme.card_bg[3],
            ))
            .unwrap_or_else(|| b_white.clone());

            // Outer card (radius 16)
            let card_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.5,
                    top: 0.5,
                    right: PICKER_DIP_W - 0.5,
                    bottom: dip_h - 0.5,
                },
                radiusX: 16.0,
                radiusY: 16.0,
            };
            self.rt.FillRoundedRectangle(&card_rr, &b_card);
            self.rt.DrawRoundedRectangle(&card_rr, &b_border, 1.0, None);

            let il = PAD;
            let ir = PICKER_DIP_W - PAD;

            // Header (y = 12..44)
            let close_rc = D2D_RECT_F {
                left: ir - 24.0,
                top: PAD + 2.0,
                right: ir,
                bottom: PAD + 26.0,
            };
            hits.close = RectF::from_d2d(close_rc);
            if hover == Some(PickerHover::Close) {
                let crr = D2D1_ROUNDED_RECT {
                    rect: close_rc,
                    radiusX: 6.0,
                    radiusY: 6.0,
                };
                self.rt.FillRoundedRectangle(&crr, &b_btn_idle);
            }
            let cx = (close_rc.left + close_rc.right) * 0.5;
            let cy = (close_rc.top + close_rc.bottom) * 0.5;
            let d = 4.0;
            self.rt.DrawLine(
                Vector2 { X: cx - d, Y: cy - d },
                Vector2 { X: cx + d, Y: cy + d },
                if hover == Some(PickerHover::Close) {
                    &b_white
                } else {
                    &b_white70
                },
                1.4,
                None,
            );
            self.rt.DrawLine(
                Vector2 { X: cx + d, Y: cy - d },
                Vector2 { X: cx - d, Y: cy + d },
                if hover == Some(PickerHover::Close) {
                    &b_white
                } else {
                    &b_white70
                },
                1.4,
                None,
            );

            let title_rc = D2D_RECT_F {
                left: il,
                top: PAD,
                right: close_rc.left - 8.0,
                bottom: PAD + 18.0,
            };
            self.draw_text("Выбор наушников", &self.fmt_title, &title_rc, &b_white);

            let sub_rc = D2D_RECT_F {
                left: il,
                top: PAD + 18.0,
                right: close_rc.left - 8.0,
                bottom: PAD + HEADER_H,
            };
            self.draw_text(
                "Выберите устройство Bluetooth",
                &self.fmt_meta,
                &sub_rc,
                &b_white70,
            );

            // Device rows
            let list_top = PAD + HEADER_H + PAD;
            let needs_scroll = items.len() > MAX_VISIBLE_ROWS;
            let row_r = if needs_scroll { ir - 8.0 } else { ir };

            for v in 0..vis_rows {
                let idx = scroll_top + v;
                if idx >= items.len() {
                    break;
                }
                let c = &items[idx];
                let rt_top = list_top + v as f32 * (ROW_H + ROW_GAP);
                let rc = D2D_RECT_F {
                    left: il,
                    top: rt_top,
                    right: row_r,
                    bottom: rt_top + ROW_H,
                };
                hits.rows.push((idx, RectF::from_d2d(rc)));

                let rr = D2D1_ROUNDED_RECT {
                    rect: rc,
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                let is_sel = idx == selected;
                let is_hov = hover == Some(PickerHover::Row(idx));
                if is_sel {
                    self.rt.FillRoundedRectangle(&rr, &b_row_sel);
                    self.rt.DrawRoundedRectangle(&rr, &b_accent, 1.0, None);
                } else if is_hov {
                    self.rt.FillRoundedRectangle(&rr, &b_row_hov);
                    self.rt.DrawRoundedRectangle(&rr, &b_border, 1.0, None);
                } else {
                    self.rt.FillRoundedRectangle(&rr, &b_inset);
                }

                // Status dot
                let dot = D2D1_ELLIPSE {
                    point: Vector2 {
                        X: il + 14.0,
                        Y: rt_top + ROW_H * 0.5,
                    },
                    radiusX: 3.5,
                    radiusY: 3.5,
                };
                if c.connected {
                    self.rt.FillEllipse(&dot, &b_accent);
                } else {
                    self.rt.DrawEllipse(&dot, &b_muted, 1.2, None);
                }

                // Device name
                let name_rc = D2D_RECT_F {
                    left: il + 28.0,
                    top: rt_top + 6.0,
                    right: row_r - 12.0,
                    bottom: rt_top + 22.0,
                };
                self.draw_text(&c.name, &self.fmt_name, &name_rc, &b_white);

                // MAC address (tabular)
                let mac_rc = D2D_RECT_F {
                    left: il + 28.0,
                    top: rt_top + 22.0,
                    right: row_r - 92.0,
                    bottom: rt_top + 38.0,
                };
                self.draw_text_tabular(&c.format_mac(), &self.fmt_meta, &mac_rc, &b_white70);

                // Right-aligned status
                let st_rc = D2D_RECT_F {
                    left: row_r - 92.0,
                    top: rt_top + 22.0,
                    right: row_r - 12.0,
                    bottom: rt_top + 38.0,
                };
                self.draw_text(
                    if c.connected {
                        "Подключено"
                    } else {
                        "Сопряжено"
                    },
                    &self.fmt_meta_right,
                    &st_rc,
                    if c.connected { &b_accent } else { &b_muted },
                );
            }

            // Thin scroll indicator if more than MAX_VISIBLE_ROWS devices
            if needs_scroll {
                let track_h = vis_rows as f32 * ROW_H + (vis_rows - 1) as f32 * ROW_GAP;
                let thumb_h = (track_h * (vis_rows as f32 / items.len() as f32)).max(24.0);
                let max_scroll = (items.len() - vis_rows) as f32;
                let thumb_y = list_top + (track_h - thumb_h) * (scroll_top as f32 / max_scroll);
                let tr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: ir - 3.0,
                        top: thumb_y,
                        right: ir,
                        bottom: thumb_y + thumb_h,
                    },
                    radiusX: 1.5,
                    radiusY: 1.5,
                };
                self.rt.FillRoundedRectangle(&tr, &b_muted);
            }

            // Footer buttons
            let foot_top = dip_h - PAD - FOOTER_H;
            let connect_w = 112.0;
            let cancel_w = 84.0;
            let connect_rc = D2D_RECT_F {
                left: ir - connect_w,
                top: foot_top,
                right: ir,
                bottom: foot_top + FOOTER_H,
            };
            let cancel_rc = D2D_RECT_F {
                left: connect_rc.left - 8.0 - cancel_w,
                top: foot_top,
                right: connect_rc.left - 8.0,
                bottom: foot_top + FOOTER_H,
            };
            hits.connect = RectF::from_d2d(connect_rc);
            hits.cancel = RectF::from_d2d(cancel_rc);

            let cancel_rr = D2D1_ROUNDED_RECT {
                rect: cancel_rc,
                radiusX: 8.0,
                radiusY: 8.0,
            };
            self.rt.FillRoundedRectangle(
                &cancel_rr,
                if hover == Some(PickerHover::Cancel) {
                    &b_btn_hov
                } else {
                    &b_btn_idle
                },
            );
            self.draw_text("Отмена", &self.fmt_btn, &cancel_rc, &b_white);

            let connect_rr = D2D1_ROUNDED_RECT {
                rect: connect_rc,
                radiusX: 8.0,
                radiusY: 8.0,
            };
            self.rt.FillRoundedRectangle(&connect_rr, &b_accent);
            if hover == Some(PickerHover::Connect) {
                self.rt.FillRoundedRectangle(&connect_rr, &b_row_hov);
            }
            self.draw_text("Подключить", &self.fmt_btn, &connect_rc, &b_contrast);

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
}

struct PickerState<'a> {
    hwnd: HWND,
    renderer: PickerRenderer,
    dib: DibBuffer,
    scale: f32,
    items: &'a [Candidate],
    theme: Theme,
    selected: usize,
    scroll_top: usize,
    hover: Option<PickerHover>,
    tracking_leave: bool,
    hits: PickerHits,
    confirmed: bool,
    done: bool,
}

impl<'a> PickerState<'a> {
    fn ensure_visible(&mut self) {
        let vis = self.items.len().clamp(1, MAX_VISIBLE_ROWS);
        if self.selected < self.scroll_top {
            self.scroll_top = self.selected;
        } else if self.selected >= self.scroll_top + vis {
            self.scroll_top = self.selected + 1 - vis;
        }
    }

    fn render(&mut self) {
        self.hits = self.renderer.draw_into(
            &self.dib,
            self.scale,
            self.items,
            self.selected,
            self.scroll_top,
            self.hover,
            &self.theme,
        );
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

pub fn pick_device(owner: HWND, items: &[Candidate], theme: Theme) -> Option<Candidate> {
    if items.is_empty() {
        return None;
    }

    let Ok(renderer) = PickerRenderer::new() else {
        return None;
    };
    let class_name = w!("CmfTrayDevicePickerD2DClass");
    let dip_h = picker_dip_h(items.len());

    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(picker_wndproc),
            hInstance: hinst,
            lpszClassName: class_name,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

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
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_err() || dpi_x == 0
        {
            dpi_x = 96;
        }
        let scale = dpi_x as f32 / 96.0;
        let pw = (PICKER_DIP_W * scale).round() as i32;
        let ph = (dip_h * scale).round() as i32;
        let wa = mi.rcWork;
        let x = wa.left + ((wa.right - wa.left) - pw) / 2;
        let y = wa.top + ((wa.bottom - wa.top) - ph) / 2;

        let Ok(dib) = DibBuffer::new(pw, ph) else {
            return None;
        };

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name,
            w!("Выбор наушников"),
            WS_POPUP,
            x,
            y,
            pw,
            ph,
            Some(owner),
            None,
            Some(hinst),
            None,
        )
        .ok()?;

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
        apply_acrylic(hwnd, theme.acrylic_gradient);

        let mut state = PickerState {
            hwnd,
            renderer,
            dib,
            scale,
            items,
            theme,
            selected: 0,
            scroll_top: 0,
            hover: None,
            tracking_leave: false,
            hits: PickerHits::default(),
            confirmed: false,
            done: false,
        };
        state.render();

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut state as *mut PickerState) as isize);

        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        let _ = InvalidateRect(Some(hwnd), None, false);

        let mut msg = MSG::default();
        while !state.done && GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = EnableWindow(owner, true);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);

        let result = if state.confirmed {
            items.get(state.selected).cloned()
        } else {
            None
        };
        drop(state);
        crate::flyout::trim_working_set();
        result
    }
}

unsafe extern "system" fn picker_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PickerState<'_> };
    if !ptr.is_null() {
        let st = unsafe { &mut *ptr };
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                st.render();
                unsafe {
                    let mut ps = PAINTSTRUCT::default();
                    let hdc = BeginPaint(hwnd, &mut ps);
                    let _ = BitBlt(hdc, 0, 0, st.dib.w, st.dib.h, Some(st.dib.dc), 0, 0, SRCCOPY);
                    let _ = EndPaint(hwnd, &ps);
                }
                return LRESULT(0);
            }
            WM_CLOSE => {
                st.confirmed = false;
                st.done = true;
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_ESCAPE.0 {
                    st.confirmed = false;
                    st.done = true;
                } else if vk == VK_RETURN.0 {
                    st.confirmed = true;
                    st.done = true;
                } else if vk == VK_UP.0 && st.selected > 0 {
                    st.selected -= 1;
                    st.ensure_visible();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                } else if vk == VK_DOWN.0 && st.selected + 1 < st.items.len() {
                    st.selected += 1;
                    st.ensure_visible();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                if st.items.len() > MAX_VISIBLE_ROWS {
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
                    let max_scroll = st.items.len() - MAX_VISIBLE_ROWS;
                    if delta > 0 && st.scroll_top > 0 {
                        st.scroll_top -= 1;
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    } else if delta < 0 && st.scroll_top < max_scroll {
                        st.scroll_top += 1;
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                if !st.tracking_leave {
                    st.tracking_leave = true;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                }
                let (x, y) = st.lparam_dip(lparam);
                let hit = st.hits.hit_at(x, y);
                if hit != st.hover {
                    st.hover = hit;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                return LRESULT(0);
            }
            WM_MOUSELEAVE_CODE => {
                st.tracking_leave = false;
                if st.hover.is_some() {
                    st.hover = None;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                return LRESULT(0);
            }
            WM_SETCURSOR => {
                let cursor_id = if st
                    .cursor_dip()
                    .and_then(|(x, y)| st.hits.hit_at(x, y))
                    .is_some()
                {
                    IDC_HAND
                } else {
                    IDC_ARROW
                };
                unsafe {
                    let _ = SetCursor(LoadCursorW(None, cursor_id).ok());
                }
                return LRESULT(1);
            }
            WM_LBUTTONDOWN => {
                let (x, y) = st.lparam_dip(lparam);
                match st.hits.hit_at(x, y) {
                    Some(PickerHover::Close | PickerHover::Cancel) => {
                        st.confirmed = false;
                        st.done = true;
                    }
                    Some(PickerHover::Connect) => {
                        st.confirmed = true;
                        st.done = true;
                    }
                    Some(PickerHover::Row(idx)) => {
                        st.selected = idx;
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    None => {}
                }
                return LRESULT(0);
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = st.lparam_dip(lparam);
                if let Some(PickerHover::Row(idx)) = st.hits.hit_at(x, y) {
                    st.selected = idx;
                    st.confirmed = true;
                    st.done = true;
                }
                return LRESULT(0);
            }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Renders a sample device picker frame into a PNG file for visual QA.
pub fn render_picker_preview_png(out_path: &str) -> Result<(), String> {
    let items = [
        Candidate {
            name: "CMF Buds Pro 2".to_string(),
            address: 0x2C_BE_EB_12_34_56,
            connected: true,
            authenticated: true,
        },
        Candidate {
            name: "Nothing Ear (a)".to_string(),
            address: 0x2C_BE_EB_AA_BB_CC,
            connected: false,
            authenticated: true,
        },
        Candidate {
            name: "Sony WH-1000XM5".to_string(),
            address: 0x88_C9_E8_44_55_66,
            connected: false,
            authenticated: true,
        },
    ];
    let renderer = PickerRenderer::new()?;
    let scale = 1.5f32;
    let w = (PICKER_DIP_W * scale).round() as i32;
    let h = (picker_dip_h(items.len()) * scale).round() as i32;
    let dib = DibBuffer::new(w, h)?;

    let mut theme_cache = crate::theme::ThemeCache::default();
    let theme = theme_cache.extract();
    let _ = renderer.draw_into(
        &dib,
        scale,
        &items,
        0,
        0,
        Some(PickerHover::Row(1)),
        &theme,
    );

    let slice = unsafe { std::slice::from_raw_parts(dib.bits, (w * h * 4) as usize) };
    sprites::write_png_file(out_path, w as u32, h as u32, slice)
}
