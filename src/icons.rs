//! Creates cached pixel-art cat HICON handles for the Windows system tray.

use std::mem::size_of;

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO};

use crate::sprites::{self, Sprite};

pub struct TrayIcons {
    pub connected: HICON,
    pub disconnected: HICON,
}

impl TrayIcons {
    pub fn create(size: i32) -> Result<Self, String> {
        let conn_sp = sprites::tray_connected();
        let disc_sp = sprites::tray_disconnected();
        let factor = ((size.max(16) as u32) / conn_sp.w.max(1)).max(1);
        let connected = hicon_from_sprite(&conn_sp, factor)?;
        let disconnected = hicon_from_sprite(&disc_sp, factor)?;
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

fn hicon_from_sprite(sprite: &Sprite, factor: u32) -> Result<HICON, String> {
    let (w, h, pixels) = sprite.upscale_bgra_premul(factor.max(1));
    unsafe {
        let dc = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down DIB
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
        let _ = DeleteDC(dc);

        if !bits.is_null() {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), pixels.len());
        }

        let hbm_mask = CreateBitmap(w as i32, h as i32, 1, 1, None);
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
    fn tray_icons_render_successfully() {
        let icons = TrayIcons::create(32).expect("TrayIcons::create failed");
        assert!(!icons.connected.is_invalid());
        assert!(!icons.disconnected.is_invalid());
    }
}
