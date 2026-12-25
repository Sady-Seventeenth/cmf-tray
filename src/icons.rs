//! Renders the embedded Nothing/CMF earbuds SVG logo into two cached HICON handles via Direct2D.

use std::mem::size_of;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_END_CLOSED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1CreateFactory, ID2D1Factory, ID2D1PathGeometry,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO};
use windows_numerics::{Matrix3x2, Vector2};

// Nothing / CMF earbuds logo paths (viewBox 0 0 800 800).
const SVG_PATH_1: &str = "M170.244 157.028C241.553 111.281 330.501 122.737 368.915 182.615C402.984 235.72 385.86 309.075 331.807 356.904V602.965C331.807 640.52 301.362 670.965 263.807 670.965H260.807C223.251 670.965 192.807 640.52 192.807 602.965V445.253C128.134 467.231 95.611 439.561 72.1201 410.356C18.9422 344.245 70.8721 279.009 94.9688 265.426C101.958 224.402 128.424 183.857 170.244 157.028Z";
const SVG_PATH_2: &str = "M430.383 182.614C468.797 122.736 557.745 111.281 629.054 157.028C670.874 183.857 697.339 224.402 704.328 265.426C728.424 279.008 780.356 344.244 727.178 410.356C703.687 439.561 671.164 467.231 606.491 445.253V602.965C606.491 640.52 576.046 670.965 538.491 670.965H535.491C497.936 670.965 467.491 640.52 467.491 602.965V356.904C413.437 309.075 396.314 235.719 430.383 182.614Z";

pub struct TrayIcons {
    pub connected: HICON,
    pub disconnected: HICON,
}

impl TrayIcons {
    pub fn create(size: i32) -> Result<Self, String> {
        let connected = render_icon(size, [1.0, 1.0, 1.0])?;
        let disconnected = render_icon(size, [150.0 / 255.0, 150.0 / 255.0, 150.0 / 255.0])?;
        Ok(Self {
            connected,
            disconnected,
        })
    }
}

impl Drop for TrayIcons {
    fn drop(&mut self) {
        unsafe {
            if !self.connected.is_invalid() {
                let _ = DestroyIcon(self.connected);
            }
            if !self.disconnected.is_invalid() {
                let _ = DestroyIcon(self.disconnected);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SvgCmd {
    MoveTo(f32, f32),
    CubicTo(f32, f32, f32, f32, f32, f32),
    VLineTo(f32),
    HLineTo(f32),
    Close,
}

fn parse_svg_path(d: &str) -> Vec<SvgCmd> {
    let bytes = d.as_bytes();
    let mut i = 0;
    let mut cmds = Vec::new();
    let mut active = b' ';

    let skip_sep = |idx: &mut usize| {
        while *idx < bytes.len()
            && matches!(bytes[*idx], b' ' | b'\t' | b'\r' | b'\n' | b',')
        {
            *idx += 1;
        }
    };

    let read_num = |idx: &mut usize| -> Option<f32> {
        skip_sep(idx);
        let start = *idx;
        if *idx < bytes.len() && matches!(bytes[*idx], b'-' | b'+') {
            *idx += 1;
        }
        let mut seen_digit = false;
        while *idx < bytes.len() && (bytes[*idx].is_ascii_digit() || bytes[*idx] == b'.') {
            if bytes[*idx].is_ascii_digit() {
                seen_digit = true;
            }
            *idx += 1;
        }
        if !seen_digit {
            *idx = start;
            return None;
        }
        std::str::from_utf8(&bytes[start..*idx]).ok()?.parse().ok()
    };

    loop {
        skip_sep(&mut i);
        if i >= bytes.len() {
            break;
        }
        if bytes[i].is_ascii_alphabetic() {
            active = bytes[i];
            i += 1;
        }
        match active {
            b'M' => {
                let (Some(x), Some(y)) = (read_num(&mut i), read_num(&mut i)) else {
                    break;
                };
                cmds.push(SvgCmd::MoveTo(x, y));
            }
            b'C' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    read_num(&mut i),
                    read_num(&mut i),
                    read_num(&mut i),
                    read_num(&mut i),
                    read_num(&mut i),
                    read_num(&mut i),
                ) else {
                    break;
                };
                cmds.push(SvgCmd::CubicTo(x1, y1, x2, y2, x, y));
            }
            b'V' => {
                let Some(y) = read_num(&mut i) else {
                    break;
                };
                cmds.push(SvgCmd::VLineTo(y));
            }
            b'H' => {
                let Some(x) = read_num(&mut i) else {
                    break;
                };
                cmds.push(SvgCmd::HLineTo(x));
            }
            b'Z' | b'z' => {
                cmds.push(SvgCmd::Close);
                active = b' ';
            }
            _ => break,
        }
    }
    cmds
}

fn build_geometry(factory: &ID2D1Factory, d: &str) -> Result<ID2D1PathGeometry, String> {
    let cmds = parse_svg_path(d);
    unsafe {
        let geo = factory
            .CreatePathGeometry()
            .map_err(|e| format!("CreatePathGeometry failed: {e}"))?;
        let sink = geo
            .Open()
            .map_err(|e| format!("PathGeometry::Open failed: {e}"))?;

        let mut cur_x = 0.0f32;
        let mut cur_y = 0.0f32;
        let mut open_fig = false;

        for cmd in cmds {
            match cmd {
                SvgCmd::MoveTo(x, y) => {
                    if open_fig {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    }
                    sink.BeginFigure(Vector2 { X: x, Y: y }, D2D1_FIGURE_BEGIN_FILLED);
                    cur_x = x;
                    cur_y = y;
                    open_fig = true;
                }
                SvgCmd::CubicTo(x1, y1, x2, y2, x, y) => {
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: Vector2 { X: x1, Y: y1 },
                        point2: Vector2 { X: x2, Y: y2 },
                        point3: Vector2 { X: x, Y: y },
                    });
                    cur_x = x;
                    cur_y = y;
                }
                SvgCmd::VLineTo(y) => {
                    sink.AddLine(Vector2 { X: cur_x, Y: y });
                    cur_y = y;
                }
                SvgCmd::HLineTo(x) => {
                    sink.AddLine(Vector2 { X: x, Y: cur_y });
                    cur_x = x;
                }
                SvgCmd::Close => {
                    if open_fig {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        open_fig = false;
                    }
                }
            }
        }
        if open_fig {
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        }
        sink.Close()
            .map_err(|e| format!("GeometrySink::Close failed: {e}"))?;
        Ok(geo)
    }
}

fn render_icon(size: i32, rgb: [f32; 3]) -> Result<HICON, String> {
    unsafe {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
            .map_err(|e| format!("D2D1CreateFactory failed: {e}"))?;

        let geo1 = build_geometry(&factory, SVG_PATH_1)?;
        let geo2 = build_geometry(&factory, SVG_PATH_2)?;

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
        let rt = factory
            .CreateDCRenderTarget(&rt_props)
            .map_err(|e| format!("CreateDCRenderTarget failed: {e}"))?;

        let dc = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm_color = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(|e| format!("CreateDIBSection failed: {e}"))?;
        let old = SelectObject(dc, hbm_color.into());

        let rect = RECT {
            left: 0,
            top: 0,
            right: size,
            bottom: size,
        };
        rt.BindDC(dc, &rect)
            .map_err(|e| format!("BindDC failed: {e}"))?;

        let brush = rt
            .CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: rgb[0],
                    g: rgb[1],
                    b: rgb[2],
                    a: 1.0,
                },
                None,
            )
            .map_err(|e| format!("CreateSolidColorBrush failed: {e}"))?;

        let scale = size as f32 / 800.0;
        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }));
        rt.SetTransform(&Matrix3x2::scale(scale, scale));
        rt.FillGeometry(&geo1, &brush, None);
        rt.FillGeometry(&geo2, &brush, None);
        let draw_res = rt.EndDraw(None, None);

        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        if let Err(e) = draw_res {
            let _ = DeleteObject(hbm_color.into());
            return Err(format!("EndDraw failed: {e}"));
        }

        let hbm_mask = CreateBitmap(size, size, 1, 1, None);
        let ii = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let icon = CreateIconIndirect(&ii);
        let _ = DeleteObject(hbm_mask.into());
        let _ = DeleteObject(hbm_color.into());
        icon.map_err(|e| format!("CreateIconIndirect failed: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_paths_parse_cleanly() {
        let c1 = parse_svg_path(SVG_PATH_1);
        let c2 = parse_svg_path(SVG_PATH_2);
        assert!(matches!(c1.first(), Some(SvgCmd::MoveTo(_, _))));
        assert!(matches!(c1.last(), Some(SvgCmd::Close)));
        assert!(matches!(c2.first(), Some(SvgCmd::MoveTo(_, _))));
        assert!(matches!(c2.last(), Some(SvgCmd::Close)));
        assert!(c1.len() >= 10);
        assert!(c2.len() >= 10);
    }

    #[test]
    fn tray_icons_render_successfully() {
        let icons = TrayIcons::create(32).expect("TrayIcons::create failed");
        assert!(!icons.connected.is_invalid());
        assert!(!icons.disconnected.is_invalid());
    }
}
