//! System tray icon (Shell_NotifyIconW), balloon notifications, command IDs, and autostart.

use std::mem::size_of;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::HICON;
use windows_core::w;

pub const TRAY_ICON_ID: u32 = 1;

// Context menu command IDs (used by src/menu.rs and src/main.rs)
pub const CMD_SWITCH_AUDIO: usize = 1001;
pub const CMD_ANC_HIGH: usize = 1002;
pub const CMD_ANC_TRANS: usize = 1003;
pub const CMD_ANC_OFF: usize = 1004;
pub const CMD_LAT_TOGGLE: usize = 1005;
pub const CMD_OPEN_PANEL: usize = 1007;
pub const CMD_RECONNECT: usize = 1008;
pub const CMD_CHOOSE_DEVICE: usize = 1009;
pub const CMD_AUTOSTART: usize = 1010;
pub const CMD_QUIT: usize = 1011;

fn copy_wide(dst: &mut [u16], text: &str) {
    dst.fill(0);
    for (i, ch) in text
        .encode_utf16()
        .take(dst.len().saturating_sub(1))
        .enumerate()
    {
        dst[i] = ch;
    }
}

pub struct TrayIcon {
    hwnd: HWND,
    callback_msg: u32,
}

impl TrayIcon {
    pub fn add(hwnd: HWND, callback_msg: u32, icon: HICON, tooltip: &str) -> Self {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: callback_msg,
            hIcon: icon,
            ..Default::default()
        };
        copy_wide(&mut nid.szTip, tooltip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }
        Self { hwnd, callback_msg }
    }

    pub fn update(&self, icon: HICON, tooltip: &str) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: self.callback_msg,
            hIcon: icon,
            ..Default::default()
        };
        copy_wide(&mut nid.szTip, tooltip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn update_tip(&self, tooltip: &str) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_TIP,
            ..Default::default()
        };
        copy_wide(&mut nid.szTip, tooltip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn notify(&self, title: &str, msg: &str, warning: bool) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_INFO,
            dwInfoFlags: if warning { NIIF_WARNING } else { NIIF_INFO },
            ..Default::default()
        };
        copy_wide(&mut nid.szInfoTitle, title);
        copy_wide(&mut nid.szInfo, msg);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn remove(&self) {
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
    }
}

// --- Windows Autostart (HKCU\Software\Microsoft\Windows\CurrentVersion\Run\CmfTray) ---

pub fn is_autostart() -> bool {
    let mut byte_len: u32 = 0;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            w!("CmfTray"),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut byte_len),
        )
        .is_ok()
    }
}

pub fn set_autostart(on: bool) {
    unsafe {
        let mut hkey = Default::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            None,
            None,
            Default::default(),
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
        .is_err()
        {
            return;
        }
        if on {
            if let Ok(exe) = std::env::current_exe() {
                let val = format!("\"{}\"", exe.display());
                let wide: Vec<u16> = val.encode_utf16().chain(std::iter::once(0)).collect();
                let bytes = std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2);
                let _ = RegSetValueExW(hkey, w!("CmfTray"), None, REG_SZ, Some(bytes));
            }
        } else {
            let _ = RegDeleteValueW(hkey, w!("CmfTray"));
        }
        let _ = RegCloseKey(hkey);
    }
}
