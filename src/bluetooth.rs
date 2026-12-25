//! Native Windows Bluetooth SPP (RFCOMM) client using bthprops.cpl + Winsock2.

use std::collections::VecDeque;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::thread;

use windows::Win32::Devices::Bluetooth::{
    BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS, BTHPROTO_RFCOMM,
    BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindNextDevice,
    SOCKADDR_BTH,
};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinSock::{
    INVALID_SOCKET, SD_BOTH, SOCK_STREAM, SOCKADDR, SOCKET, SOCKET_ERROR, WSADATA,
    WSAStartup, closesocket, connect, recv, send, shutdown, socket,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::protocol::{FrameDecoder, SPP_SERVICE_UUID};

const AF_BTH: u16 = 32;

static WSA_INIT: Once = Once::new();

fn ensure_wsa() {
    WSA_INIT.call_once(|| unsafe {
        let mut wsa = WSADATA::default();
        let _ = WSAStartup(0x0202, &mut wsa);
    });
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub name: String,
    pub address: u64,
    #[allow(dead_code)]
    pub authenticated: bool,
    pub connected: bool,
}

impl Candidate {
    pub fn format_mac(&self) -> String {
        let b = self.address.to_be_bytes();
        format!(
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            b[2], b[3], b[4], b[5], b[6], b[7]
        )
    }
}

#[derive(Debug)]
pub enum BtEvent {
    Frame(Vec<u8>),
    Disconnected,
    ConnectResult(Result<Candidate, String>),
}

fn device_priority(c: &Candidate) -> u8 {
    let lower = c.name.to_ascii_lowercase();
    if lower.contains("phone") {
        return 0;
    }
    let is_earbuds = lower.contains("cmf")
        || lower.contains("buds")
        || lower.contains("ear")
        || lower.contains("nothing");
    if !is_earbuds {
        return 1;
    }
    if c.connected { 4 } else { 2 }
}

/// Enumerate paired Bluetooth devices sorted by earbud priority (connected earbuds first).
pub fn list_paired_earbuds() -> Vec<Candidate> {
    let mut result = Vec::new();
    let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: true.into(),
        fReturnRemembered: true.into(),
        fReturnUnknown: false.into(),
        fReturnConnected: true.into(),
        fIssueInquiry: false.into(),
        cTimeoutMultiplier: 0,
        hRadio: Default::default(),
    };

    unsafe {
        let mut info = BLUETOOTH_DEVICE_INFO {
            dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            ..Default::default()
        };
        let Ok(handle) = BluetoothFindFirstDevice(&params, &mut info) else {
            return result;
        };

        loop {
            let end = info
                .szName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szName.len());
            let name = String::from_utf16_lossy(&info.szName[..end]);
            let name = if name.is_empty() {
                "(unknown)".to_string()
            } else {
                name
            };
            let address = info.Address.Anonymous.ullLong;
            result.push(Candidate {
                name,
                address,
                authenticated: info.fAuthenticated.as_bool(),
                connected: info.fConnected.as_bool(),
            });

            info.dwSize = size_of::<BLUETOOTH_DEVICE_INFO>() as u32;
            if BluetoothFindNextDevice(handle, &mut info).is_err() {
                break;
            }
        }
        let _ = BluetoothFindDeviceClose(handle);
    }

    result.sort_by_key(|c| std::cmp::Reverse(device_priority(c)));
    result
}

pub struct RfcommClient {
    socket: Arc<Mutex<Option<SOCKET>>>,
    connected: Arc<AtomicBool>,
}

impl Default for RfcommClient {
    fn default() -> Self {
        Self::new()
    }
}

impl RfcommClient {
    pub fn new() -> Self {
        Self {
            socket: Arc::new(Mutex::new(None)),
            connected: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    pub fn connect(
        &self,
        addr: u64,
        notify_hwnd: isize,
        event_msg: u32,
        queue: Arc<Mutex<VecDeque<BtEvent>>>,
    ) -> Result<(), String> {
        self.disconnect();
        ensure_wsa();

        let sock = unsafe {
            socket(
                i32::from(AF_BTH),
                SOCK_STREAM,
                BTHPROTO_RFCOMM as i32,
            )
            .map_err(|e| format!("socket() failed: {e}"))?
        };
        if sock == INVALID_SOCKET {
            return Err("socket() returned INVALID_SOCKET".to_string());
        }

        let sa = SOCKADDR_BTH {
            addressFamily: AF_BTH,
            btAddr: addr,
            serviceClassId: SPP_SERVICE_UUID,
            port: 0, // Let Windows perform SDP lookup for the SPP channel
        };

        let rc = unsafe {
            connect(
                sock,
                (&sa as *const SOCKADDR_BTH).cast::<SOCKADDR>(),
                size_of::<SOCKADDR_BTH>() as i32,
            )
        };
        if rc == SOCKET_ERROR {
            unsafe {
                let _ = closesocket(sock);
            }
            return Err("connect() failed".to_string());
        }

        {
            let mut guard = self.socket.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(sock);
        }
        self.connected.store(true, Ordering::Release);

        let socket_arc = Arc::clone(&self.socket);
        let connected_arc = Arc::clone(&self.connected);
        let sock_raw = sock.0;

        thread::Builder::new()
            .name("SppReader".to_string())
            .spawn(move || {
                let sock = SOCKET(sock_raw);
                let mut buf = [0u8; 1024];
                let mut decoder = FrameDecoder::default();

                while connected_arc.load(Ordering::Acquire) {
                    let n = unsafe { recv(sock, &mut buf, Default::default()) };
                    if n <= 0 {
                        break;
                    }
                    let frames = decoder.push(&buf[..n as usize]);
                    if !frames.is_empty() {
                        if let Ok(mut q) = queue.lock() {
                            for f in frames {
                                q.push_back(BtEvent::Frame(f));
                            }
                        }
                        unsafe {
                            let _ = PostMessageW(
                                Some(HWND(notify_hwnd as *mut _)),
                                event_msg,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                }

                // Clear socket only if we are still the active connection
                let mut cleared = false;
                if let Ok(mut guard) = socket_arc.lock() {
                    if guard.is_some_and(|s| s.0 == sock_raw) {
                        *guard = None;
                        unsafe {
                            let _ = closesocket(sock);
                        }
                        cleared = true;
                    }
                }
                if cleared || connected_arc.swap(false, Ordering::AcqRel) {
                    connected_arc.store(false, Ordering::Release);
                    if let Ok(mut q) = queue.lock() {
                        q.push_back(BtEvent::Disconnected);
                    }
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(notify_hwnd as *mut _)),
                            event_msg,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            })
            .map_err(|e| {
                self.disconnect();
                format!("spawn reader failed: {e}")
            })?;

        Ok(())
    }

    pub fn send(&self, frame: &[u8]) -> Result<(), String> {
        let guard = self.socket.lock().unwrap_or_else(|e| e.into_inner());
        let Some(sock) = *guard else {
            return Err("Not connected".to_string());
        };
        let mut offset = 0;
        while offset < frame.len() {
            let n = unsafe { send(sock, &frame[offset..], Default::default()) };
            if n <= 0 {
                return Err("send() failed".to_string());
            }
            offset += n as usize;
        }
        Ok(())
    }

    pub fn disconnect(&self) {
        self.connected.store(false, Ordering::Release);
        let sock = self
            .socket
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(s) = sock {
            unsafe {
                let _ = shutdown(s, SD_BOTH);
                let _ = closesocket(s);
            }
        }
    }
}

impl Drop for RfcommClient {
    fn drop(&mut self) {
        self.disconnect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sockaddr_bth_size_is_30() {
        assert_eq!(size_of::<SOCKADDR_BTH>(), 30);
    }

    #[test]
    fn priority_orders_connected_earbuds_first_and_ignores_phone() {
        let phone = Candidate {
            name: "My Phone".into(),
            address: 1,
            authenticated: true,
            connected: true,
        };
        let other = Candidate {
            name: "BT Speaker".into(),
            address: 2,
            authenticated: true,
            connected: true,
        };
        let buds_off = Candidate {
            name: "CMF Buds Pro 2".into(),
            address: 3,
            authenticated: true,
            connected: false,
        };
        let buds_on = Candidate {
            name: "Nothing Ear (a)".into(),
            address: 4,
            authenticated: true,
            connected: true,
        };
        assert_eq!(device_priority(&phone), 0);
        assert_eq!(device_priority(&other), 1);
        assert_eq!(device_priority(&buds_off), 2);
        assert_eq!(device_priority(&buds_on), 4);
    }

    #[test]
    fn format_mac_outputs_colon_hex() {
        let c = Candidate {
            name: "CMF".into(),
            address: 0x0000_AA_BB_CC_DD_EE_FF,
            authenticated: true,
            connected: true,
        };
        assert_eq!(c.format_mac(), "AA:BB:CC:DD:EE:FF");
    }
}
