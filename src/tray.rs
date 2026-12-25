//! System tray icon (Shell_NotifyIconW), Russian context menu, balloon notifications, and autostart.

use std::mem::size_of;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HICON, HMENU, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, PostMessageW, SetForegroundWindow,
    SetMenuDefaultItem, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TrackPopupMenuEx, WM_NULL,
};
use windows_core::{HSTRING, w};

use crate::protocol::AncMode;

pub const TRAY_ICON_ID: u32 = 1;

// Context menu command IDs
pub const CMD_SWITCH_AUDIO: usize = 1001;
pub const CMD_ANC_HIGH: usize = 1002;
pub const CMD_ANC_TRANS: usize = 1003;
pub const CMD_ANC_OFF: usize = 1004;
pub const CMD_LAT_ON: usize = 1005;
pub const CMD_LAT_OFF: usize = 1006;
pub const CMD_OPEN_PANEL: usize = 1007;
pub const CMD_RECONNECT: usize = 1008;
pub const CMD_CHOOSE_DEVICE: usize = 1009;
pub const CMD_AUTOSTART: usize = 1010;
pub const CMD_QUIT: usize = 1011;

fn copy_wide(dst: &mut [u16], text: &str) {
    dst.fill(0);
    for (i, ch) in text.encode_utf16().take(dst.len().saturating_sub(1)).enumerate() {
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

pub struct MenuState<'a> {
    pub connected: bool,
    pub device_name: &'a str,
    pub phone_audio: bool,
    pub anc: Option<AncMode>,
    pub low_lag: Option<bool>,
    pub autostart: bool,
}

pub fn show_context_menu(hwnd: HWND, st: &MenuState<'_>) -> Option<usize> {
    unsafe {
        let menu: HMENU = CreatePopupMenu().ok()?;

        // Status line (disabled)
        let status_text = if st.connected {
            format!("● {}", st.device_name)
        } else {
            "○ Отключено".to_string()
        };
        let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &HSTRING::from(status_text));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

        // Bold audio switch item
        let switch_text = if st.phone_audio {
            "🔊 Вернуть звук на ноутбук"
        } else {
            "📱 Отдать звук телефону"
        };
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            CMD_SWITCH_AUDIO,
            &HSTRING::from(switch_text),
        );
        let _ = SetMenuDefaultItem(menu, CMD_SWITCH_AUDIO as u32, 0);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

        // ANC submenu
        let anc_menu = CreatePopupMenu().ok()?;
        let nc_on = st.anc.is_some_and(AncMode::is_anc_on);
        let _ = AppendMenuW(
            anc_menu,
            MF_STRING | if nc_on { MF_CHECKED } else { Default::default() },
            CMD_ANC_HIGH,
            w!("Шумоподавление"),
        );
        let _ = AppendMenuW(
            anc_menu,
            MF_STRING
                | if st.anc == Some(AncMode::Transparency) {
                    MF_CHECKED
                } else {
                    Default::default()
                },
            CMD_ANC_TRANS,
            w!("Прозрачность"),
        );
        let _ = AppendMenuW(
            anc_menu,
            MF_STRING
                | if st.anc == Some(AncMode::Off) {
                    MF_CHECKED
                } else {
                    Default::default()
                },
            CMD_ANC_OFF,
            w!("Выключено"),
        );
        let _ = AppendMenuW(
            menu,
            MF_POPUP | if st.connected { Default::default() } else { MF_GRAYED },
            anc_menu.0 as usize,
            w!("Управление шумом"),
        );

        // Low-latency submenu
        let lat_menu = CreatePopupMenu().ok()?;
        let _ = AppendMenuW(
            lat_menu,
            MF_STRING | if st.low_lag == Some(true) { MF_CHECKED } else { Default::default() },
            CMD_LAT_ON,
            w!("Вкл"),
        );
        let _ = AppendMenuW(
            lat_menu,
            MF_STRING | if st.low_lag == Some(false) { MF_CHECKED } else { Default::default() },
            CMD_LAT_OFF,
            w!("Выкл"),
        );
        let lat_label = match st.low_lag {
            Some(true) => "Режим низкой задержки (Вкл)",
            Some(false) => "Режим низкой задержки (Выкл)",
            None => "Режим низкой задержки",
        };
        let _ = AppendMenuW(
            menu,
            MF_POPUP | if st.connected { Default::default() } else { MF_GRAYED },
            lat_menu.0 as usize,
            &HSTRING::from(lat_label),
        );

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_PANEL, w!("Открыть панель"));
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            CMD_RECONNECT,
            if st.connected {
                w!("Переподключить")
            } else {
                w!("Подключить")
            },
        );
        let _ = AppendMenuW(menu, MF_STRING, CMD_CHOOSE_DEVICE, w!("Выбрать устройство…"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

        let _ = AppendMenuW(
            menu,
            MF_STRING | if st.autostart { MF_CHECKED } else { Default::default() },
            CMD_AUTOSTART,
            w!("Автозапуск с Windows"),
        );
        let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Выход"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(
            menu,
            (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, Default::default(), Default::default());
        let _ = DestroyMenu(menu);

        if cmd.0 > 0 {
            Some(cmd.0 as usize)
        } else {
            None
        }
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
