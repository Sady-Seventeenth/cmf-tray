//! Compact custom Direct2D + Acrylic RMB context menu (replaces bulky Win11 TrackPopupMenuEx).

use std::mem::size_of;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap,
    ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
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
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW,
    GetWindowRect, GWLP_USERDATA, IDC_ARROW, IDC_HAND, IsWindowVisible, LoadCursorW, PostMessageW,
    RegisterClassW, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SetCursor,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WM_SETCURSOR, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::w;
use windows_numerics::Vector2;

use crate::flyout::{DibBuffer, apply_acrylic, rgb_f, rgba_f};
use crate::protocol::AncMode;
use crate::sprites;
use crate::theme::Theme;
use crate::tray::{
    CMD_ANC_HIGH, CMD_ANC_OFF, CMD_ANC_TRANS, CMD_AUTOSTART, CMD_CHOOSE_DEVICE, CMD_LAT_TOGGLE,
    CMD_OPEN_PANEL, CMD_QUIT, CMD_RECONNECT, CMD_SWITCH_AUDIO,
};

const WM_MOUSELEAVE_CODE: u32 = 0x02A3;

const MENU_DIP_W: f32 = 228.0;
const MENU_PAD: f32 = 6.0;
const ROW_H: f32 = 25.0;
const SEP_H: f32 = 7.0;

// Menu height sum:
// pad(6) + status(22) + sep(7) + audio(28) + sep(7)
// + anc(26) + gap(2) + lat(25) + sep(7)
// + open(25) + reconnect(25) + choose(25) + sep(7)
// + autostart(25) + quit(25) + pad(6) = 268.0
const MENU_DIP_H: f32 = 268.0;

#[derive(Clone, Copy)]
struct MenuHit {
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    cmd: usize,
    enabled: bool,
}

impl MenuHit {
    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.l && x <= self.r && y >= self.t && y <= self.b
    }
}

#[derive(Clone)]
pub struct ContextMenuState {
    pub connected: bool,
    pub device_name: String,
    pub phone_audio: bool,
    pub anc: Option<AncMode>,
    pub low_lag: Option<bool>,
    pub autostart: bool,
    pub theme: Theme,
}

impl Default for ContextMenuState {
    fn default() -> Self {
        Self {
            connected: false,
            device_name: "CMF Buds".to_string(),
            phone_audio: false,
            anc: None,
            low_lag: None,
            autostart: false,
            theme: Theme::default(),
        }
    }
}

struct MenuRenderer {
    _d2d: ID2D1Factory,
    _dwrite: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    bmp_cat_pc: ID2D1Bitmap,
    bmp_cat_phone: ID2D1Bitmap,
    fmt_status: IDWriteTextFormat,
    fmt_item: IDWriteTextFormat,
    fmt_item_bold: IDWriteTextFormat,
    fmt_right: IDWriteTextFormat,
    fmt_pill: IDWriteTextFormat,
}

impl MenuRenderer {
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

            let bmp_cat_pc = sprites::create_d2d_bitmap(&rt, &sprites::cat_pc())?;
            let bmp_cat_phone = sprites::create_d2d_bitmap(&rt, &sprites::cat_phone())?;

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
                fmt_status: make_fmt(11.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                fmt_item: make_fmt(12.0, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                fmt_item_bold: make_fmt(12.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                fmt_right: make_fmt(11.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                fmt_pill: make_fmt(10.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                _d2d: d2d,
                _dwrite: dwrite,
                rt,
                bmp_cat_pc,
                bmp_cat_phone,
            })
        }
    }

    fn draw_into(
        &self,
        dib: &DibBuffer,
        scale: f32,
        st: &ContextMenuState,
        hover_cmd: Option<usize>,
    ) -> Vec<MenuHit> {
        let mut hits = Vec::with_capacity(12);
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
            let b_muted = brush(rgba_f(255, 255, 255, 0x66)).unwrap_or_else(|| b_white.clone());
            let b_sep = brush(rgba_f(255, 255, 255, 0x22)).unwrap_or_else(|| b_white.clone());
            let b_border = brush(rgba_f(255, 255, 255, 0x26)).unwrap_or_else(|| b_white.clone());
            let b_hover = brush(rgba_f(255, 255, 255, 0x18)).unwrap_or_else(|| b_white.clone());
            let b_hover_quit = brush(rgba_f(0xE5, 0x39, 0x35, 0x45)).unwrap_or_else(|| b_white.clone());
            let b_inset = brush(rgba_f(0, 0, 0, 0x55)).unwrap_or_else(|| b_white.clone());
            let b_accent = brush(rgb_f(st.theme.accent)).unwrap_or_else(|| b_white.clone());
            let b_contrast = brush(rgb_f(st.theme.contrast)).unwrap_or_else(|| b_white.clone());
            let b_subtle = brush(rgba_f(
                st.theme.accent_subtle[0],
                st.theme.accent_subtle[1],
                st.theme.accent_subtle[2],
                st.theme.accent_subtle[3],
            ))
            .unwrap_or_else(|| b_white.clone());
            let b_card = brush(rgba_f(
                st.theme.card_bg[0],
                st.theme.card_bg[1],
                st.theme.card_bg[2],
                0xEE,
            ))
            .unwrap_or_else(|| b_white.clone());

            // Outer card
            let card_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.5,
                    top: 0.5,
                    right: MENU_DIP_W - 0.5,
                    bottom: MENU_DIP_H - 0.5,
                },
                radiusX: 10.0,
                radiusY: 10.0,
            };
            self.rt.FillRoundedRectangle(&card_rr, &b_card);
            self.rt.DrawRoundedRectangle(&card_rr, &b_border, 1.0, None);

            let il = MENU_PAD;
            let ir = MENU_DIP_W - MENU_PAD;
            let iw = ir - il;
            let mut y = MENU_PAD;

            let draw_sep = |cy: &mut f32| {
                let line_y = (*cy + SEP_H * 0.5).round() + 0.5;
                self.rt.DrawLine(
                    Vector2 { X: il + 4.0, Y: line_y },
                    Vector2 { X: ir - 4.0, Y: line_y },
                    &b_sep,
                    1.0,
                    None,
                );
                *cy += SEP_H;
            };

            let draw_row_bg = |l: f32, t: f32, r: f32, b: f32, br: &ID2D1SolidColorBrush| {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b },
                    radiusX: 6.0,
                    radiusY: 6.0,
                };
                self.rt.FillRoundedRectangle(&rr, br);
            };

            // 1. Status header (22 DIP)
            let dot_cx = il + 12.0;
            let dot_cy = y + 11.0;
            let dot = D2D1_ELLIPSE {
                point: Vector2 { X: dot_cx, Y: dot_cy },
                radiusX: 3.2,
                radiusY: 3.2,
            };
            if st.connected {
                self.rt.FillEllipse(&dot, &b_accent);
            } else {
                self.rt.DrawEllipse(&dot, &b_muted, 1.2, None);
            }
            let status_txt = if st.connected {
                st.device_name.as_str()
            } else {
                "Отключено"
            };
            let status_rc = D2D_RECT_F {
                left: il + 22.0,
                top: y,
                right: ir - 6.0,
                bottom: y + 22.0,
            };
            self.draw_text(
                status_txt,
                &self.fmt_status,
                &status_rc,
                if st.connected { &b_white70 } else { &b_muted },
            );
            y += 22.0;
            draw_sep(&mut y);

            // 2. Audio source switch row with pixel-art cat sprite (28 DIP)
            let ah = 28.0;
            if hover_cmd == Some(CMD_SWITCH_AUDIO) {
                draw_row_bg(il, y, ir, y + ah, &b_hover);
            } else if st.phone_audio {
                draw_row_bg(il, y, ir, y + ah, &b_subtle);
            }
            hits.push(MenuHit {
                l: il,
                t: y,
                r: ir,
                b: y + ah,
                cmd: CMD_SWITCH_AUDIO,
                enabled: true,
            });
            let cat_rc = sprites::rect_at((il + 6.0).round(), (y + (ah - 16.0) * 0.5).round(), 20.0, 16.0);
            let bmp = if st.phone_audio {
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
            let switch_label = if st.phone_audio {
                "Вернуть звук на ПК"
            } else {
                "Отдать звук телефону"
            };
            let sw_rc = D2D_RECT_F {
                left: il + 32.0,
                top: y,
                right: ir - 6.0,
                bottom: y + ah,
            };
            self.draw_text(switch_label, &self.fmt_item_bold, &sw_rc, &b_white);
            y += ah;
            draw_sep(&mut y);

            // 3. Inline Noise Control pill buttons (26 DIP)
            let anc_h = 26.0;
            let track_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: il,
                    top: y,
                    right: ir,
                    bottom: y + anc_h,
                },
                radiusX: 7.0,
                radiusY: 7.0,
            };
            self.rt.FillRoundedRectangle(&track_rr, &b_inset);
            let pw = (iw - 4.0) / 3.0;
            let anc_defs = [
                (0, CMD_ANC_HIGH, "Шум", st.anc.is_some_and(AncMode::is_anc_on)),
                (1, CMD_ANC_TRANS, "Прозр.", st.anc == Some(AncMode::Transparency)),
                (2, CMD_ANC_OFF, "Выкл", st.anc == Some(AncMode::Off)),
            ];
            for (idx, cmd, label, active) in anc_defs {
                let pl = il + 2.0 + pw * idx as f32;
                let pr = pl + pw;
                let pt = y + 2.0;
                let pb = y + anc_h - 2.0;
                hits.push(MenuHit {
                    l: pl,
                    t: pt,
                    r: pr,
                    b: pb,
                    cmd,
                    enabled: st.connected,
                });
                let pill_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: pl, top: pt, right: pr, bottom: pb },
                    radiusX: 5.0,
                    radiusY: 5.0,
                };
                if st.connected && active {
                    self.rt.FillRoundedRectangle(&pill_rr, &b_accent);
                } else if st.connected && hover_cmd == Some(cmd) {
                    self.rt.FillRoundedRectangle(&pill_rr, &b_hover);
                }
                let text_br = if !st.connected {
                    &b_muted
                } else if active {
                    &b_contrast
                } else {
                    &b_white
                };
                self.draw_text(label, &self.fmt_pill, &pill_rr.rect, text_br);
            }
            y += anc_h + 2.0;

            // 4. Inline Low Latency toggle row (25 DIP)
            if st.connected && hover_cmd == Some(CMD_LAT_TOGGLE) {
                draw_row_bg(il, y, ir, y + ROW_H, &b_hover);
            }
            hits.push(MenuHit {
                l: il,
                t: y,
                r: ir,
                b: y + ROW_H,
                cmd: CMD_LAT_TOGGLE,
                enabled: st.connected,
            });
            let lat_lbl_rc = D2D_RECT_F {
                left: il + 8.0,
                top: y,
                right: ir - 58.0,
                bottom: y + ROW_H,
            };
            self.draw_text(
                "Низкая задержка",
                &self.fmt_item,
                &lat_lbl_rc,
                if st.connected { &b_white } else { &b_muted },
            );
            let (lat_val, lat_br) = if !st.connected {
                ("—", &b_muted)
            } else {
                match st.low_lag {
                    Some(true) => ("✓ Вкл", &b_accent),
                    Some(false) => ("Выкл", &b_white70),
                    None => ("—", &b_muted),
                }
            };
            let lat_val_rc = D2D_RECT_F {
                left: ir - 58.0,
                top: y,
                right: ir - 8.0,
                bottom: y + ROW_H,
            };
            self.draw_text(lat_val, &self.fmt_right, &lat_val_rc, lat_br);
            y += ROW_H;
            draw_sep(&mut y);

            // 5. Simple menu items
            let mut draw_item =
                |cy: &mut f32, cmd: usize, label: &str, right_mark: Option<&str>, is_quit: bool| {
                    if hover_cmd == Some(cmd) {
                        draw_row_bg(
                            il,
                            *cy,
                            ir,
                            *cy + ROW_H,
                            if is_quit { &b_hover_quit } else { &b_hover },
                        );
                    }
                    hits.push(MenuHit {
                        l: il,
                        t: *cy,
                        r: ir,
                        b: *cy + ROW_H,
                        cmd,
                        enabled: true,
                    });
                    let rc = D2D_RECT_F {
                        left: il + 8.0,
                        top: *cy,
                        right: ir - 26.0,
                        bottom: *cy + ROW_H,
                    };
                    self.draw_text(label, &self.fmt_item, &rc, &b_white);
                    if let Some(mark) = right_mark {
                        let mrc = D2D_RECT_F {
                            left: ir - 26.0,
                            top: *cy,
                            right: ir - 8.0,
                            bottom: *cy + ROW_H,
                        };
                        self.draw_text(mark, &self.fmt_right, &mrc, &b_accent);
                    }
                    *cy += ROW_H;
                };

            draw_item(&mut y, CMD_OPEN_PANEL, "Открыть панель", None, false);
            draw_item(
                &mut y,
                CMD_RECONNECT,
                if st.connected {
                    "Переподключить"
                } else {
                    "Подключить"
                },
                None,
                false,
            );
            draw_item(&mut y, CMD_CHOOSE_DEVICE, "Выбрать устройство…", None, false);
            draw_sep(&mut y);
            draw_item(
                &mut y,
                CMD_AUTOSTART,
                "Автозапуск с Windows",
                if st.autostart { Some("✓") } else { None },
                false,
            );
            draw_item(&mut y, CMD_QUIT, "Выход", None, true);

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

pub struct ContextMenu {
    hwnd: HWND,
    owner_hwnd: HWND,
    action_msg: u32,
    renderer: MenuRenderer,
    dib: Option<DibBuffer>,
    scale: f32,
    state: ContextMenuState,
    hits: Vec<MenuHit>,
    hover_cmd: Option<usize>,
    tracking_leave: bool,
}

impl ContextMenu {
    pub fn create(owner_hwnd: HWND, action_msg: u32) -> Result<Box<Self>, String> {
        let renderer = MenuRenderer::new()?;
        let class_name = w!("CmfTrayContextMenuClass");
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(menu_wndproc),
                hInstance: hinst,
                lpszClassName: class_name,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class_name,
                w!("CMF Menu"),
                WS_POPUP,
                0,
                0,
                MENU_DIP_W as i32,
                MENU_DIP_H as i32,
                None,
                None,
                Some(hinst),
                None,
            )
            .map_err(|e| format!("CreateWindowExW menu: {e}"))?;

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

            let state = ContextMenuState::default();
            apply_acrylic(hwnd, state.theme.acrylic_gradient);

            let boxed = Box::new(Self {
                hwnd,
                owner_hwnd,
                action_msg,
                renderer,
                dib: None,
                scale: 1.0,
                state,
                hits: Vec::new(),
                hover_cmd: None,
                tracking_leave: false,
            });
            let ptr = Box::into_raw(boxed);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            Ok(Box::from_raw(ptr))
        }
    }

    pub fn hide(&mut self) {
        self.hover_cmd = None;
        self.tracking_leave = false;
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub fn show_at_cursor(&mut self, state: ContextMenuState) {
        self.state = state;
        self.hover_cmd = None;
        self.tracking_leave = false;
        apply_acrylic(self.hwnd, self.state.theme.acrylic_gradient);
        self.position_at_cursor();
        self.render_dib();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn position_at_cursor(&mut self) {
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

            let pw = (MENU_DIP_W * scale).round() as i32;
            let ph = (MENU_DIP_H * scale).round() as i32;
            let margin = (6.0 * scale).round() as i32;
            let wa = mi.rcWork;

            let mut x = pt.x;
            let mut y = pt.y - ph;
            if x + pw + margin > wa.right {
                x = wa.right - pw - margin;
            }
            if x < wa.left + margin {
                x = wa.left + margin;
            }
            if y < wa.top + margin {
                y = (pt.y + margin).min(wa.bottom - ph - margin);
            }
            if y + ph + margin > wa.bottom {
                y = wa.bottom - ph - margin;
            }

            if self.dib.as_ref().is_none_or(|d| d.w != pw || d.h != ph) {
                self.dib = DibBuffer::new(pw, ph).ok();
            }

            let _ = SetWindowPos(self.hwnd, None, x, y, pw, ph, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    fn render_dib(&mut self) {
        let Some(ref dib) = self.dib else {
            return;
        };
        self.hits = self
            .renderer
            .draw_into(dib, self.scale, &self.state, self.hover_cmd);
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<usize> {
        self.hits
            .iter()
            .find(|h| h.enabled && h.contains(x, y))
            .map(|h| h.cmd)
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
                    self.hide();
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                if wparam.0 == VK_ESCAPE.0 as usize {
                    self.hide();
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
                let (x, y) = self.lparam_dip(lparam);
                let hit = self.hit_at(x, y);
                if hit != self.hover_cmd {
                    self.hover_cmd = hit;
                    unsafe {
                        let _ = InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE_CODE => {
                self.tracking_leave = false;
                if self.hover_cmd.is_some() {
                    self.hover_cmd = None;
                    unsafe {
                        let _ = InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                let cursor_id = if self.cursor_dip().and_then(|(x, y)| self.hit_at(x, y)).is_some()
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
            WM_LBUTTONUP => {
                let (x, y) = self.lparam_dip(lparam);
                if let Some(cmd) = self.hit_at(x, y) {
                    self.hide();
                    unsafe {
                        let _ = PostMessageW(
                            Some(self.owner_hwnd),
                            self.action_msg,
                            WPARAM(cmd),
                            LPARAM(0),
                        );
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

impl Drop for ContextMenu {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_invalid() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe extern "system" fn menu_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ContextMenu };
    if !ptr.is_null() {
        let menu = unsafe { &mut *ptr };
        if let Some(res) = menu.handle_message(msg, wparam, lparam) {
            return res;
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Renders a sample RMB context menu frame into a PNG file for visual QA.
pub fn render_menu_preview_png(out_path: &str) -> Result<(), String> {
    let renderer = MenuRenderer::new()?;
    let scale = 1.5f32;
    let w = (MENU_DIP_W * scale).round() as i32;
    let h = (MENU_DIP_H * scale).round() as i32;
    let dib = DibBuffer::new(w, h)?;

    let mut theme_cache = crate::theme::ThemeCache::default();
    let st = ContextMenuState {
        connected: true,
        device_name: "CMF Buds Pro 2".to_string(),
        phone_audio: false,
        anc: Some(AncMode::AncHigh),
        low_lag: Some(true),
        autostart: true,
        theme: theme_cache.extract(),
    };
    let _ = renderer.draw_into(&dib, scale, &st, Some(CMD_OPEN_PANEL));

    let slice = unsafe { std::slice::from_raw_parts(dib.bits, (w * h * 4) as usize) };
    sprites::write_png_file(out_path, w as u32, h as u32, slice)
}
