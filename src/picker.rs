//! Native Win32 modal dialog for manually selecting a paired Bluetooth device.

use std::ffi::c_void;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DEFAULT_GUI_FONT, DeleteObject, GetStockObject, HFONT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GWLP_USERDATA,
    IDC_ARROW, IsDialogMessageW, LB_ADDSTRING, LB_GETCURSEL, LB_SETCURSEL, LBN_DBLCLK,
    LoadCursorW, MSG, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SendMessageW,
    SetWindowLongPtrW, ShowWindow, TranslateMessage, WM_CLOSE, WM_COMMAND,
    WM_SETFONT, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_OVERLAPPED, WS_SYSMENU,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows_core::{HSTRING, w};

use crate::bluetooth::Candidate;

const ID_LIST: isize = 101;
const ID_OK: isize = 1;
const ID_CANCEL: isize = 2;

struct PickerState {
    list_hwnd: HWND,
    selected: Option<usize>,
    done: bool,
}

pub fn pick_device(owner: HWND, items: &[Candidate]) -> Option<Candidate> {
    if items.is_empty() {
        return None;
    }

    let class_name = w!("CmfTrayDevicePickerClass");
    let win_w = 390;
    let win_h = 300;

    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(picker_wndproc),
            hInstance: hinst,
            lpszClassName: class_name,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(
                (windows::Win32::Graphics::Gdi::COLOR_BTNFACE.0 + 1) as *mut c_void,
            ),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let x = (sx - win_w) / 2;
        let y = (sy - win_h) / 2;

        let hwnd = CreateWindowExW(
            Default::default(),
            class_name,
            w!("Выбор наушников"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            win_w,
            win_h,
            Some(owner),
            None,
            Some(hinst),
            None,
        )
        .ok()?;

        let font = HFONT(GetStockObject(DEFAULT_GUI_FONT).0);

        let list_hwnd = CreateWindowExW(
            Default::default(),
            w!("LISTBOX"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WS_VSCROLL | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(0x0001 /* LBS_NOTIFY */),
            10,
            10,
            win_w - 36,
            win_h - 92,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(ID_LIST as *mut _)),
            Some(hinst),
            None,
        )
        .unwrap_or_default();
        let _ = SendMessageW(list_hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));

        for c in items {
            let text = HSTRING::from(format!("{}  ({})", c.name, c.format_mac()));
            let _ = SendMessageW(
                list_hwnd,
                LB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(text.as_ptr() as isize)),
            );
        }
        let _ = SendMessageW(list_hwnd, LB_SETCURSEL, Some(WPARAM(0)), Some(LPARAM(0)));

        let ok_btn = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Подключить"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE((BS_DEFPUSHBUTTON) as u32),
            win_w - 226,
            win_h - 74,
            110,
            28,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(ID_OK as *mut _)),
            Some(hinst),
            None,
        )
        .unwrap_or_default();
        let _ = SendMessageW(ok_btn, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));

        let cancel_btn = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Отмена"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE((BS_PUSHBUTTON) as u32),
            win_w - 108,
            win_h - 74,
            82,
            28,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(ID_CANCEL as *mut _)),
            Some(hinst),
            None,
        )
        .unwrap_or_default();
        let _ = SendMessageW(cancel_btn, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));

        let mut state = PickerState {
            list_hwnd,
            selected: None,
            done: false,
        };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut state as *mut PickerState) as isize);

        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetFocus(Some(list_hwnd));

        let mut msg = MSG::default();
        while !state.done && GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = windows::Win32::UI::WindowsAndMessaging::TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let _ = TranslateMessage;

        let _ = EnableWindow(owner, true);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
        let _ = DeleteObject(font.into());

        state.selected.and_then(|idx| items.get(idx).cloned())
    }
}

unsafe extern "system" fn picker_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PickerState };
    if !ptr.is_null() {
        let state = unsafe { &mut *ptr };
        match msg {
            WM_CLOSE => {
                state.selected = None;
                state.done = true;
                return LRESULT(0);
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as isize;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if id == ID_OK || (id == ID_LIST && code == LBN_DBLCLK) {
                    let idx = unsafe { SendMessageW(state.list_hwnd, LB_GETCURSEL, None, None).0 };
                    if idx >= 0 {
                        state.selected = Some(idx as usize);
                    }
                    state.done = true;
                    return LRESULT(0);
                } else if id == ID_CANCEL {
                    state.selected = None;
                    state.done = true;
                    return LRESULT(0);
                }
            }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
